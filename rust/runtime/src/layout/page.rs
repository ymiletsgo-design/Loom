use super::box_model::{Insets, Size};
use super::drafts::{Draft, DraftField};
use super::engine::{Layout, Measurer, TextAnswer};
use super::flights::Flights;
use super::geometry::{Report, Target};
use super::legend::Legend;
use super::shapes;
use super::rows::{NONE_ROW, is_measured};
use super::style::{Align, Input, LayoutStyle, flag};
use super::templates::NodeTemplates;
use super::tree::{EMPTY_REVEAL, Kind, NIL, ParentChange, Tree, bit};
use super::window::{Asked, Margins, Pin, PinnedRow};
use crate::hashing::{Map, WordHasher};
use crate::display::{
    View,
    ConstInks, Defaults, EffectTable, Effects, GradientSpace, GradientSpaces, HostWallpaper,
    MotionLimits, Movers, Paint, Paints, Pose, Reach, Rgba, Scene, Theme,
};
use crate::controls::{Point, code_entry::TypedCode, field_drag::FieldHold, field_style::FieldHost};
use crate::identity::InstanceId;
use crate::access::TextLink;
use crate::model::{Frame, Value};
use crate::session::{Edit, EvaluatedProperty, HostRows, Instance, Kept, RowFacts, RowInputs, Session};
use std::collections::{HashMap, hash_map::Entry};
use crate::values::{Error, Result, Values};
use std::hash::{Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

pub(super) const TEXT: u16 = 0;
pub(super) const VALUE: u16 = 30;
pub(super) const ID: u16 = 48;
pub(super) const VERTICAL: u16 = 188;
pub(super) const LINE_WIDTH: u16 = 119;
pub(super) const LINEAR: u16 = 169;
const LINE_LIMIT: u16 = 27;
const IMAGE: u16 = 29;
pub(super) const BINDING: u16 = 37;
pub(crate) const STEPS: u16 = 65;
pub(crate) const MARKERS: u16 = 66;
pub(super) const CONTENT_INSETS: u16 = 245;
const SERIES: u16 = 207;
const CHART_OPTIONS: u16 = 211;
pub(super) const GLASS_WAVE: u16 = 279;
const SPANS: u16 = 125;
const MARKDOWN: u16 = 67;
const MAX_SPANS: usize = 512;
const PAINT_ONLY: [u64; 5] = [
    0x6dcffc39c0fe0000,
    0xc03e6001fffffff1,
    0x27ff6fbfe33c0787,
    0xea8ffffe7e377fc6,
    0x233bf7e5d8c,
];

pub(crate) fn resizes(kind: u8, key: u16) -> bool {
    (kind == Kind::Scroll as u8 && key == super::style::key::ANCHOR) || affects_layout(key)
}

pub fn affects_layout(key: u16) -> bool {
    PAINT_ONLY
        .get(key as usize / 64)
        .is_none_or(|word| word >> (key % 64) & 1 == 0)
}

pub(crate) fn input<'a>(values: Values<'a>, value: Value) -> Result<Input<'a>> {
    Ok(match value {
        Value::Null => Input::Null,
        Value::Bool(v) => Input::Bool(v),
        Value::Int(v) => Input::Int(v),
        Value::Double(v) => Input::Double(v),
        Value::String(id) => Input::Text(values.string(id)?),
        other => Input::Aggregate {
            empty: !values.truth(other)?,
        },
    })
}

pub(crate) enum PreviousHints {
    Changes(Vec<HintChange>),
    Full(Vec<f64>),
}

pub(crate) enum HintChange {
    Row(usize, f64),
    Range(Edit, Vec<f64>),
}

impl PreviousHints {
    pub(crate) fn new() -> Self {
        Self::Changes(Vec::new())
    }

    pub(crate) fn refresh(&mut self, heights: &mut Vec<f64>) {
        if let Self::Changes(changes) = self {
            let mut old = std::mem::take(heights);
            for change in changes.drain(..).rev() {
                match change {
                    HintChange::Row(i, height) => old[i] = height,
                    HintChange::Range(edit, before) => {
                        old.splice(edit.start..edit.new_end, before);
                    }
                }
            }
            *self = Self::Full(old);
        }
    }
}

pub(crate) struct Learned {
    pub facts: RowFacts,
    previous_heights: PreviousHints,
    edit: Option<Edit>,
    in_place: bool,
    revision: u64,
    version: u64,
}

impl Learned {
    fn take_previous_heights(&mut self, before: usize, count: usize) -> Option<PreviousHints> {
        if let PreviousHints::Changes(changes) = &self.previous_heights
            && !changes.is_empty()
            && let Some(edit) = self.edit
        {
            let wide = !self.in_place && !edit.is_local(before, count);
            let heights = &self.facts.heights;
            let cleared = changes.iter().any(|change| match change {
                HintChange::Row(i, _) => heights[*i] < 0.,
                HintChange::Range(range, old) => {
                    !old.is_empty() && heights[range.start..range.new_end].iter().any(|&h| h < 0.)
                }
            });
            if wide || cleared {
                self.previous_heights.refresh(&mut heights.clone());
            }
        }
        let previous = std::mem::replace(&mut self.previous_heights, PreviousHints::new());
        (!self.facts.heights.is_empty()).then_some(previous)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Rest {
    revision: u64,
    edits: [u64; 3],
    numbers: [u64; 6],
    flags: [bool; 5],
}

impl Rest {
    pub(super) fn differs_only_in_revision(&self, other: &Self) -> bool {
        (self.edits, self.numbers, self.flags) == (other.edits, other.numbers, other.flags)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct LayoutKey {
    revision: u64,
    numbers: [u64; 5],
    flags: [bool; 5],
}

#[derive(Default)]
pub(super) struct ScrollScratch {
    pub(super) held: Vec<Pin>,
    pub(super) pins: Vec<Pin>,
    pub(super) pin_pool: Vec<Vec<PinnedRow>>,
    pub(super) survivor_places: Vec<(usize, f64)>,
    pub(super) survivor_starts: Vec<f64>,
    pub(super) kept: Vec<u32>,
    pub(super) built: Vec<u32>,
    pub(super) asked: Vec<Asked>,
    pub(super) reports: Vec<Report>,
    pub(super) splice_buf: Vec<u32>,
    pub(super) join_kept: Vec<u32>,
    pub(super) join_fresh: Vec<u32>,
    pub(super) join_removed: Vec<u32>,
    pub(super) joined_fresh: Vec<Range<usize>>,
    pub(super) joined_lists: Vec<u32>,
    pub(super) prep: Vec<TextPrep>,
    pub(super) prep_stack: Vec<u32>,
    pub(super) saved_heights: Vec<(u32, usize, f64)>,
}

#[derive(Default)]
struct Dirty {
    revision: u64,
    some: Vec<u32>,
    pub(super) elements: Vec<u32>,
    moved: Vec<InstanceId>,
    rows: bool,
    animates: bool,
    all: bool,
}

pub(super) mod side {
    pub(super) const KEYS: u16 = 1 << 0;
    pub(super) const POSE: u16 = 1 << 1;
    pub(super) const WATCHED: u16 = 1 << 2;
    pub(super) const MATCHING: u16 = 1 << 3;
    pub(super) const ENTRANCE: u16 = 1 << 4;
    pub(super) const TEXT_MORPH: u16 = 1 << 5;
    pub(super) const COUNTER: u16 = 1 << 6;
    pub(super) const IMAGE_FADE: u16 = 1 << 7;
    pub(super) const STEP_SCALE: u16 = 1 << 8;
    pub(super) const LEGEND: u16 = 1 << 9;
    pub(super) const REFRESHED: u16 = 1 << 10;
    pub(super) const CHART: u16 = 1 << 11;
    pub(super) const HIDDEN_WORDS: u16 = 1 << 12;
    pub(super) const MASK_SHOWN: u16 = 1 << 13;
    pub(super) const PAST_LAST_LINE: u16 = 1 << 14;
    pub(super) const EFFECTS: u16 = 1 << 15;
    pub(super) const WORDS: u16 = HIDDEN_WORDS | PAST_LAST_LINE;
}

#[derive(Clone, Copy)]
pub(super) struct Bound {
    pub(super) identity: InstanceId,
    pub(super) node: u32,
    pub(super) instance: u32,
    pub(super) content: u64,
    font: u64,
    pub(super) side: u16,
    described: u32,
    new_for_drawing: bool,
    dynamic_layer: bool,
}

const _: () = assert!(size_of::<Bound>() <= 40);

pub struct TextItem<'a> {
    pub text: &'a str,
    pub line_limit: i64,
    pub instance: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MarkedText {
    pub from: u32,
    pub to: u32,
    pub color: u32,
    pub stamp: u32,
}

/// The string of a text as a search reads it, without the places of its letters.
pub struct SearchedText {
    pub text: String,
    /// The UTF-16 ranges under a closed spoiler.
    pub covered: Vec<std::ops::Range<u32>>,
    /// The UTF-16 ranges that show a picture instead of their letters.
    pub replaced: Vec<std::ops::Range<u32>>,
    /// Only the lines of the host tell what of this text is shown.
    pub limited: bool,
}

#[derive(Clone)]
pub struct TextSpot {
    pub layout: [u64; 3],
    pub press_index: Option<usize>,
    pub instance: u32,
    pub text: String,
    pub spans: Value,
    pub inner: Frame,
    pub color: Rgba,
    pub align: Align,
    pub natural: bool,
    pub indents_from_right: bool,
    pub uncovered: f64,
    pub point: Point,
}

impl TextSpot {
    pub fn link_range(&self, values: Values<'_>, at: usize) -> Option<Range<usize>> {
        use crate::builtins::spans::ranges::{Attribute, regions};
        match self.spans {
            Value::List(items) => {
                let mut start = 0;
                for &item in values.list(items).ok()?.iter().take(MAX_SPANS) {
                    let text = if matches!(item, Value::Record(_)) { values.lookup(item, "text").ok()? } else { item };
                    let end = start + values.text(text).ok()?.len();
                    if at < end {
                        return (values.lookup(item, "link").ok()? != Value::Null).then_some(start..end);
                    }
                    start = end;
                }
                None
            }
            Value::Spans(id) => {
                let offset = self.text.get(..at)?.encode_utf16().count() as u32;
                let link = regions(values, id, Attribute::Link).ok()?.into_iter().find(|r| r.units.contains(&offset))?;
                let byte = |units| {
                    let mut count = 0;
                    self.text.chars().take_while(|c| {
                        count += c.len_utf16() as u32;
                        count <= units
                    }).map(char::len_utf8).sum()
                };
                Some(byte(link.units.start)..byte(link.units.end))
            }
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TextPress {
    Hidden,
    Link(String),
    Action(Box<crate::controls::text_actions::TextActionHit>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownLetter {
    pub units: Range<usize>,
    pub frame: Frame,
    pub line: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ShownText {
    pub text: String,
    pub letters: Vec<ShownLetter>,
}

#[derive(Clone, Copy)]
pub struct TextPrep {
    pub instance: u32,
    pub line_limit: i64,
    pub width: f64,
    pub exact: bool,
}

pub type ImageDimensions = fn(name: &str, dark: bool) -> Option<[f64; 2]>;

pub trait TextHost {
    fn opening_scene(&mut self, _session: &Session<'_>, _instance: usize, _frame: Frame) -> Option<std::sync::Arc<dyn crate::host::SceneHost>> {
        None
    }

    fn media_time(&mut self) -> Option<f64> { None }
    fn segment_width(&mut self, _label: &str, _size: f32) -> Option<f64> { None }
    fn marker_width(&mut self, _size: f32) -> Option<f64> { None }
    fn line_size(&mut self, _text: &str, _size: f32, _weight: f32, _room: Option<f64>) -> Option<Size> { None }
    fn weighted_width(&mut self, _label: &str, _size: f32, _weight: &str) -> Option<f64> { None }
    fn text(&mut self, item: TextItem<'_>, max_width: f64) -> TextAnswer;
    fn styled_text(&mut self, item: TextItem<'_>, width: f64, _: Values<'_>, _: &[EvaluatedProperty]) -> TextAnswer {
        self.text(item, width)
    }
    fn image(&mut self, name: &str) -> Size;
    fn text_lines(&mut self, _item: TextItem<'_>, _width: f64, _: &Session<'_>) -> Option<(f64, usize)> { None }
    fn icon_size(&mut self, name: &str) -> Option<Size> {
        Some(self.image(name)).filter(|s| s.width > 0. && s.height > 0.)
    }
    fn page_text(&mut self, item: TextItem<'_>, width: f64, session: &Session<'_>, props: &[EvaluatedProperty], _spans: Value, _line_breaks: Option<bool>) -> TextAnswer {
        self.styled_text(item, width, session.values(), props)
    }
    fn page_image(&mut self, item: ImageItem<'_>, _: &Session<'_>) -> Size {
        self.image(item.name)
    }
    fn page_media(&mut self, _instance: u32, _offered: Size, _: &Session<'_>) -> Option<Size> {
        None
    }
    fn page_control(&mut self, _instance: u32, _width: f64, _: &Session<'_>) -> Option<Size> {
        None
    }
    fn page_hosts_field(&mut self, instance: u32, width: f64, session: &Session<'_>) -> bool {
        self.page_control(instance, width, session).is_some()
    }
    fn text_size_only(&self) -> bool {
        false
    }
    fn page_text_uses_session(&self) -> bool {
        false
    }
    fn page_image_uses_session(&self) -> bool {
        false
    }
    fn text_broke(&mut self, _: InstanceId) -> Option<bool> {
        None
    }
    fn first_baseline(&mut self, _: InstanceId) -> Option<f64> {
        None
    }
    fn text_link(&mut self, _: TextSpot, _: &Session<'_>) -> Option<String> {
        None
    }
    fn link_frames(&mut self, _: TextSpot, links: &[TextLink], _: &Session<'_>) -> Vec<Option<Frame>> {
        vec![None; links.len()]
    }
    fn pointer_action(&self) -> Option<&crate::controls::text_actions::TextActionHit> { None }

    fn text_press(&mut self, spot: TextSpot, session: &Session<'_>) -> Option<TextPress> {
        self.text_link(spot, session).map(TextPress::Link)
    }
    fn shown_text(&mut self, _: TextSpot, _: &Session<'_>) -> Option<ShownText> {
        None
    }
    fn text_queries(&self) -> Option<crate::host::TextQueries> {
        None
    }
    fn symbols(&self) -> Option<crate::host::DrawsSymbol> {
        None
    }
    fn image_dimensions(&self) -> Option<ImageDimensions> {
        None
    }
    fn set_text_styles(&mut self, _: Option<&crate::host::TextStyles>) {}
    fn set_theme_pictures(&mut self, _: Option<&std::path::Path>) {}
    fn set_pictures(&mut self, _: Option<crate::host::PictureSource>) {}
    fn field_prompt(&mut self, _item: TextItem<'_>, _width: f64, _: &Session<'_>, _: &[EvaluatedProperty]) -> Option<TextAnswer> {
        None
    }
    fn text_baseline(&mut self, session: &Session<'_>, instance: u32) -> Option<f64> {
        self.first_baseline(session.instances().get(instance as usize)?.identity)
    }
    fn field_baseline(&mut self, _: &Session<'_>, _instance: u32, _height: f64) -> Option<f64> {
        None
    }
    fn wants_prepare_texts(&self) -> bool {
        false
    }
    fn prepare_texts(&mut self, _items: &[TextPrep], _session: &Session<'_>) {}
    fn set_deferring_texts(&mut self, _deferring: bool) {}
    fn take_deferred_texts(&mut self) -> Vec<(u32, i64, f64)> {
        Vec::new()
    }
}

pub struct ImageItem<'a> {
    pub name: &'a str,
    pub width: Option<f64>,
    pub height: Option<f64>,
    pub instance: u32,
}

#[derive(Default)]
pub(crate) struct LetterLayout {
    pub measured: Option<(u64, u64, Frame)>,
    pub text: Option<std::sync::Arc<ShownText>>,
}

pub struct PageLayout {
    pub layout: Box<Layout>,
    drafts: Vec<Draft>,
    private_fields: Vec<InstanceId>,
    pub(crate) codes: Vec<TypedCode>,
    given_drafts: Vec<InstanceId>,
    pub row_generation: u64,
    pub row_keep: Option<f64>,
    pub(crate) draws_below: f64,
    pub(crate) spoken_row: String,
    pub(crate) keeps_rows: bool,
    pub reduces_transparency: bool,
    pub flat_glass: bool,
    pub raises_thumbs: bool,
    pub overflows_viewport: bool,
    pub(crate) button_feedback: crate::page::ButtonFeedback,
    pub fields: FieldHost,
    pub hosted_fields: std::collections::HashSet<u32>,
    pub host_texts: std::collections::HashSet<String>,
    pub host_text_layouts: super::host_text::HostTextCache,
    pub needed_host_texts: Vec<(String, i64)>,
    pub nearest_rows_only: bool,
    pub(super) overscan: Option<super::overscan::Overscan>,
    pub builds_rows_later: bool,
    pub(crate) holds_openings: bool,
    pub frames_only: bool,
    pub(crate) previewing_placement: bool,
    pub(super) openings: Vec<super::opening::Opening>,
    pub theme: Theme,
    pub(crate) defaults: Defaults,
    pub(crate) wallpaper: (HostWallpaper, i64),
    pub(crate) native_loops: bool,
    pub(crate) layer_emitters: bool,
    pub(crate) hosts_emitters: Option<crate::display::EmitterBudget>,
    pub(crate) renders_frames: bool,
    pub(crate) hosts_text: bool,
    pub(super) host_insets: Option<[f64; 2]>,
    pub(crate) host_rows: Vec<HostRows>,
    pub(crate) host_heights: Vec<(u32, Vec<f64>)>,
    pub(super) inset_scrolls: Vec<u32>,
    pub(crate) host_kept: Vec<(u64, u32)>,
    pub(crate) search_kept: Vec<(u64, u32)>,
    pub(crate) free_scroll: Option<InstanceId>,
    pub(crate) spaces: GradientSpaces,
    pub(crate) outline: Option<super::focus_outline::FocusOutline>,
    pub(crate) tabs_backwards: bool,
    pub(crate) field_hold: Option<(InstanceId, FieldHold)>,
    pub field_window: Option<crate::controls::field_window::FieldWindow>,
    pub(super) open_searches: Vec<InstanceId>,
    pub(crate) emptied_searches: Vec<InstanceId>,
    pub(crate) search_turns: Vec<(InstanceId, f64)>,
    pub(super) misspelled: Vec<super::Misspelled>,
    pub(super) outlined: (f64, u64, u64),
    worn: u64,
    pub(crate) passes: u64,
    pub(super) rested: Option<Rest>,
    pub(super) laid: Option<LayoutKey>,
    pub(super) scratch: ScrollScratch,
    serial: u64,
    pub(crate) paints: Paints,
    pub(crate) raised: usize,
    blend_paths: Option<std::sync::Arc<[crate::document::BlendPath]>>,
    pub(crate) lists_children: bool,
    pub(crate) reuses_rows: bool,
    pub(crate) reaches: Vec<Reach>,
    pub(crate) turn: u64,
    pub(crate) scene_turn: u64,
    pub(crate) effects: EffectTable,
    pub(crate) letter_text: Map<u32, LetterLayout>,
    pub(crate) chart_widths: [f64; 8],
    pub(crate) segment_widths: Map<u32, Vec<f64>>,
    pub wave_seed: Option<i64>,
    pub(crate) movers: Movers,
    pub(crate) row_flights: Vec<crate::display::RowFlight>,
    /// Whether the last frame drew a row swiped.
    pub(crate) drew_swipe: bool,
    pub(crate) hosts_row_wheel: bool,
    pub row_took_click: bool,
    pub(crate) presses: std::ops::RangeFrom<usize>,
    pub(crate) text_selection: Option<(u32, InstanceId)>,
    pub(crate) selection_press: Option<(InstanceId, bool)>,
    pub(crate) kept_selections: Vec<(usize, InstanceId)>,
    pub(crate) row_drag: Option<Box<crate::page::row_drag::RowDrag>>,
    pub(crate) given_rows: Option<Vec<crate::controls::reveal::RowState>>,
    pub(crate) matching: crate::display::Matches,
    pub(crate) tilts: crate::display::pointer_tilt::Tilts,
    pub(crate) answers: crate::display::Answers,
    pub(crate) signs: crate::display::Signs,
    pub(crate) concealed: crate::display::Concealed,
    pub(crate) draws_frame: bool,
    pub(crate) scrollers: crate::display::Scrollers,
    pub(crate) cubes: crate::display::Cubes,
    pub(crate) tabs: crate::display::Tabs,
    pub(crate) step_scales: crate::display::StepScales,
    pub(crate) charts: crate::controls::charts::Charts,
    pub(crate) tokens: crate::controls::token_input::TokenInput,
    pub(crate) searches: crate::controls::search_input::SearchInput,
    pub(crate) counters: crate::display::Counters,
    pub(crate) image_fades: crate::display::ImageFades,
    pub(crate) text_morphs: crate::display::TextMorphs,
    pub(crate) text_paths: crate::display::TextPaths,
    pub(crate) text_rolls: crate::display::TextRolls,
    pub(crate) uncovered_texts: crate::display::UncoveredTexts,
    pub(super) marked: Vec<(InstanceId, MarkedText, Vec<Frame>)>,
    marked_stamp: u32,
    pub(crate) found_marks: crate::display::FoundMarks,
    pub(crate) raised_in_scrolls: Vec<(InstanceId, usize)>,
    pub lifts_over_media: bool,
    pub(crate) watched: Map<u32, crate::display::Watched>,
    pub(crate) entrances: crate::display::Entrances,
    pub(crate) partings: crate::display::Partings,
    pub(crate) row_moves: crate::display::RowMoves,
    pub(crate) pinned: Vec<(u32, bool, Vec<super::window::PinnedRow>)>,
    pub(super) hidden_pins: Vec<super::window::Pin>,
    pub structural_animation: f64,
    pub(crate) animates: bool,
    pub(crate) host_animates: bool,
    pub(crate) load_more: super::load_more::LoadMore,
    pub(crate) sprite_notes: Vec<crate::display::SpriteNote>,
    pub(crate) page_offset: Option<f64>,
    pub(crate) other_page_offset: Option<Option<f64>>,
    pub(crate) pin_scroll: Option<Box<crate::display::PinScroll>>,
    pub(crate) pin_shifts: HashMap<InstanceId, f64>,
    pub(crate) game_queries: Option<crate::host::GameLink>,
    pub(crate) physics_focused: bool,
    pub(crate) physics_heard: crate::display::PhysicsHeard,
    pub(crate) physics_trust: crate::model::Trust,
    pub(crate) limits: MotionLimits,
    pub(super) pointed: super::Pointed,
    pub(super) is_pointed: bool,
    pub(super) state_images: Map<u32, u16>,
    pub(crate) poses: Map<u32, Pose>,
    pub(crate) pictures: usize,
    pub(super) root: u32,
    pub(super) bound: Vec<Bound>,
    pub(super) elements: Vec<u32>,
    pub(super) by_identity: Map<InstanceId, u32>,
    pub(super) by_identity_synced: bool,
    pub(super) doc_has_targets: bool,
    pub(super) siblings: super::splice::Siblings,
    pub(super) children: Vec<u32>,
    pub(super) removed: Vec<u32>,
    pub(crate) navigation: super::navigation::Navigations,
    pub(super) flights: Flights,
    pub(crate) lists: Vec<u32>,
    pub(crate) scrolls: Vec<u32>,
    pub(super) margins: Margins,
    pub(crate) keys: Map<u32, (u64, Vec<u64>)>,
    row_buffers: Option<RowLayoutBuffers>,
    pub(super) targets: Vec<Target>,
    pub(crate) facts: Map<InstanceId, Learned>,
    pub(super) holds_headers: bool,
    inputs: Map<u32, RowInputs>,
    const_inks: ConstInks,
    const_inks_gen: u64,
    templates: NodeTemplates,
    pub(super) learned: u64,
    versions: u64,
    relearned: bool,
    dirty: Dirty,
    pub(super) dress: super::tokens::Dress,
    pub without_tokens: bool,
    pub(super) revision: u64,
    pub(crate) look: u64,
}

static PAGES: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
struct RowLayoutBuffers {
    bound: Vec<Bound>,
    paints: Paints,
    nodes: Vec<super::tree::Node>,
    elements: Vec<u32>,
    heights: Vec<f64>,
    offsets: Vec<f64>,
    keys: Vec<u64>,
    facts: Vec<u64>,
}

thread_local! {
    static ROW_LAYOUT: std::cell::Cell<Option<RowLayoutBuffers>> = const { std::cell::Cell::new(None) };
}

impl PageLayout {
    pub(crate) fn begin_presses(&mut self) {
        self.presses = 0..;
        self.selection_press = None;
        self.kept_selections.clear();
    }

    pub fn follows(&self, session: &Session<'_>) -> bool {
        session.is_unchanged_since(self.revision)
    }

    pub fn remeasure(&mut self) {
        if let Some(root) = self.element(0) {
            self.layout.tree.invalidate_subtree(root);
            self.invalidate_layout();
        }
    }

    pub(crate) fn invalidate_layout(&mut self) {
        self.laid = None;
    }

    pub(crate) fn reuse_row_buffers(&mut self) {
        if let Ok(Some(mut buffers)) = ROW_LAYOUT.try_with(std::cell::Cell::take) {
            self.layout.tree.nodes = std::mem::take(&mut buffers.nodes);
            self.bound = std::mem::take(&mut buffers.bound);
            self.paints = std::mem::take(&mut buffers.paints);
            self.row_buffers = Some(buffers);
        }
    }

    pub(crate) fn release_row_buffers(&mut self) {
        let tree = &mut self.layout.tree;
        let Some(rows) = tree.largest_rows() else { return };
        let Some((_, keys)) = self.keys.values_mut().max_by_key(|(_, keys)| keys.capacity()) else { return };
        fn cleared<T>(source: &mut Vec<T>) -> Vec<T> {
            source.clear();
            std::mem::take(source)
        }
        let mut buffers = RowLayoutBuffers {
            elements: cleared(&mut rows.elements),
            heights: cleared(&mut rows.heights),
            offsets: cleared(&mut rows.offsets),
            keys: cleared(keys),
            ..Default::default()
        };
        if let Some(learned) = self.facts.values_mut().max_by_key(|v| v.facts.keys.capacity()) {
            buffers.facts = cleared(&mut learned.facts.keys);
        }
        buffers.nodes = cleared(&mut tree.nodes);
        self.paints.clear();
        buffers.paints = std::mem::take(&mut self.paints);
        buffers.bound = cleared(&mut self.bound);
        let bytes = buffers.nodes.capacity() * size_of::<super::tree::Node>()
            + buffers.bound.capacity() * size_of::<Bound>()
            + buffers.paints.capacity_bytes()
            + buffers.elements.capacity() * size_of::<u32>()
            + (buffers.offsets.capacity() + buffers.heights.capacity() + buffers.keys.capacity() + buffers.facts.capacity()) * 8;
        if bytes <= 512 * 1024 {
            let _ = ROW_LAYOUT.try_with(|slot| slot.set(Some(buffers)));
        }
    }
}

impl Default for PageLayout {
    fn default() -> Self {
        Self {
            layout: Box::default(),
            drafts: Vec::new(),
            private_fields: Vec::new(),
            codes: Vec::new(),
            given_drafts: Vec::new(),
            row_generation: 0,
            row_keep: None,
            draws_below: 0.,
            spoken_row: String::new(),
            keeps_rows: false,
            reduces_transparency: false,
            flat_glass: false,
            raises_thumbs: false,
            overflows_viewport: false,
            button_feedback: Default::default(),
            fields: FieldHost::PLAIN,
            hosted_fields: Default::default(),
            host_texts: Default::default(),
            host_text_layouts: Default::default(),
            needed_host_texts: Vec::new(),
            overscan: None,
            nearest_rows_only: false,
            builds_rows_later: false,
            holds_openings: false,
            frames_only: false,
            previewing_placement: false,
            openings: Vec::new(),
            theme: Theme::standard(false),
            defaults: Defaults::default(),
            wallpaper: Default::default(),
            native_loops: false,
            layer_emitters: false,
            hosts_emitters: None,
            renders_frames: false,
            hosts_text: false,
            host_insets: None,
            host_rows: Vec::new(),
            host_heights: Vec::new(),
            inset_scrolls: Vec::new(),
            host_kept: Vec::new(),
            search_kept: Vec::new(),
            free_scroll: None,
            spaces: Default::default(),
            outline: None,
            tabs_backwards: false,
            field_hold: None,
            field_window: None,
            open_searches: Vec::new(),
            emptied_searches: Vec::new(),
            search_turns: Vec::new(),
            misspelled: Vec::new(),
            outlined: (0., 0, 0),
            worn: 0,
            passes: 0,
            rested: None,
            laid: None,
            scratch: ScrollScratch::default(),
            serial: PAGES.fetch_add(1, Ordering::Relaxed),
            paints: Paints::default(),
            raised: 0,
            blend_paths: None,
            lists_children: true,
            reuses_rows: true,
            reaches: Vec::new(),
            effects: EffectTable::default(),
            letter_text: Map::default(),
            chart_widths: [0.; 8],
            segment_widths: Map::default(),
            wave_seed: None,
            movers: Movers::default(),
            row_flights: Vec::new(),
            drew_swipe: false,
            hosts_row_wheel: false,
            row_took_click: false,
            presses: 0..,
            text_selection: None,
            selection_press: None,
            kept_selections: Vec::new(),
            row_drag: None,
            given_rows: None,
            matching: Default::default(),
            tilts: Default::default(),
            answers: Default::default(),
            signs: Default::default(),
            concealed: Default::default(),
            draws_frame: false,
            scrollers: Default::default(),
            cubes: Default::default(),
            tabs: Default::default(),
            step_scales: Default::default(),
            charts: Default::default(),
            tokens: Default::default(),
            searches: Default::default(),
            counters: Default::default(),
            image_fades: Default::default(),
            text_morphs: Default::default(),
            text_paths: Default::default(),
            text_rolls: Default::default(),
            uncovered_texts: Default::default(),
            marked: Vec::new(),
            marked_stamp: 0,
            found_marks: Default::default(),
            raised_in_scrolls: Default::default(),
            lifts_over_media: false,
            watched: Default::default(),
            entrances: Default::default(),
            partings: Default::default(),
            row_moves: Default::default(),
            pinned: Vec::new(),
            hidden_pins: Vec::new(),
            structural_animation: 0.0,
            animates: false,
            host_animates: false,
            load_more: Default::default(),
            sprite_notes: Vec::new(),
            page_offset: None,
            other_page_offset: None,
            pin_scroll: None,
            pin_shifts: HashMap::new(),
            game_queries: None,
            physics_focused: true,
            physics_heard: Default::default(),
            physics_trust: crate::model::Trust::Untrusted,
            pointed: Default::default(),
            is_pointed: false,
            state_images: Default::default(),
            limits: MotionLimits::TRUSTED,
            turn: 0,
            scene_turn: 0,
            poses: Map::default(),
            pictures: 0,
            root: NIL,
            bound: Vec::new(),
            elements: Vec::new(),
            by_identity: Map::default(),
            by_identity_synced: false,
            doc_has_targets: false,
            siblings: Default::default(),
            children: Vec::new(),
            removed: Vec::new(),
            navigation: Default::default(),
            flights: Flights::default(),
            lists: Vec::new(),
            scrolls: Vec::new(),
            margins: Margins::default(),
            keys: Map::default(),
            row_buffers: None,
            targets: Vec::new(),
            facts: Map::default(),
            holds_headers: false,
            inputs: Map::default(),
            const_inks: ConstInks::default(),
            const_inks_gen: 0,
            templates: NodeTemplates::default(),
            learned: 0,
            versions: 0,
            relearned: false,
            dress: Default::default(),
            without_tokens: false,
            dirty: Dirty::default(),
            revision: 0,
            look: 0,
        }
    }
}

pub(super) struct Described {
    pub(super) transition: Option<crate::model::StringId>,
    pub(super) matched_id: Option<crate::model::StringId>,
    pub(super) effects: Option<Effects>,
    pub(super) style: LayoutStyle,
    pub(super) style_touched: bool,
    pub(super) content: u64,
    pub(super) font: u64,
    pub(super) value: f64,
    pub(super) insets: [f64; 2],
    pub(super) paint: Paint,
    pub(super) pose: Pose,
    pub(super) legend: Option<Legend>,
    pub(super) name: u32,
    pub(super) target: u32,
}

pub(crate) fn insets(values: Values<'_>, value: Value) -> Result<[f64; 2]> {
    let mut found = [0.0; 2];
    if let Value::Record(id) = value {
        let (keys, fields) = values.record(id)?;
        for (&key, &field) in keys.iter().zip(fields) {
            let at = match values.string(key)? {
                "top" => 0,
                "bottom" => 1,
                _ => continue,
            };
            let length = input(values, field)?.finite();
            found[at] = if length.is_nan() { 0.0 } else { length };
        }
    }
    Ok(found)
}

pub(super) fn describe(
    index: usize,
    session: &Session<'_>,
    theme: &mut Theme,
    const_inks: &mut ConstInks,
    kind: Kind,
    props: &[EvaluatedProperty],
    limits: &MotionLimits,
) -> Result<Described> {
    let values = session.values();
    let mut paint = Paint::default();
    let mut pose = Pose::default();
    let mut style = LayoutStyle::default();
    let mut style_touched = false;
    let mut hasher = WordHasher::default();
    let mut transition = None;
    let mut matched_id = None;
    let mut value = 0.0;
    let mut edges = [0.0; 2];
    let mut legend = None;
    let mut loading_chart = None;
    let mut tilt = None;
    let (mut name, mut target) = (NIL, EMPTY_REVEAL);
    let mut wave = Value::Null;
    let mut has_effects = matches!(kind, Kind::PieChart | Kind::ColorPicker | Kind::Slider | Kind::Progress | Kind::Toggle | Kind::InfiniteProgress | Kind::RadialProgress | Kind::FireTimer | Kind::VoiceBlob | Kind::GlassWave | Kind::Segments | Kind::CodeField);
    let mut font = WordHasher::default();
    let (mut is_vertical, mut is_line, mut has_width) = (false, false, false);
    for prop in props.iter().filter(|p| p.action.is_none()) {
        if paint.apply_color(theme, const_inks, values, prop.key, prop.value)? {
            continue;
        }
        if matches!(prop.key, 24..=26 | 53 | 107 | 108 | 172 | 256) {
            prop.key.hash(&mut font);
            hash_value(values, prop.value, &mut font, 0)?;
        }
        let v = input(values, prop.value)?;
        has_effects |= Effects::triggers(kind, prop.key, prop.value, v);
        is_vertical |= prop.key == VERTICAL && v.truthy();
        has_width |= prop.key == LINE_WIDTH && v.double().is_some();
        is_line |= prop.key == LINEAR && v != Input::Null;
        if Pose::has(prop.key) {
            pose.apply(prop.key, v);
        } else {
            paint.apply(prop.key, v);
        }
        match prop.key {
            250 => tilt = crate::display::pointer_tilt::Tilt::read(session, index, prop.value, theme)?,
            227 if matches!(kind, Kind::SearchField | Kind::TokenField) => {
                style.set_flag(flag::BARE_SEARCH, v.truthy());
                style_touched = true;
            }
            51 => transition = if let Value::String(id) = prop.value { Some(id) } else { None },
            73 => matched_id = if let Value::String(id) = prop.value { Some(id) } else { None },
            VALUE => value = v.double().unwrap_or(0.0),
            BINDING => {
                value = v.double().unwrap_or(0.0);
                if writes_text(kind) {
                    values.text(prop.value)?.hash(&mut hasher);
                }
            }
            SERIES if kind == Kind::ChartLegend => {
                hash_value(values, prop.value, &mut hasher, 0)?;
                legend = Some(shapes::legend(values, prop.value)?);
            }
            CHART_OPTIONS if kind == Kind::Chart => {
                hash_value(values, prop.value, &mut hasher, 0)?;
                (legend, loading_chart) = shapes::placeholder(values, prop.value)?;
            }
            ID => name = label(&values.text(prop.value)?).unwrap_or(NIL),
            TEXT if kind == Kind::HScroll => {
                target = label(&values.text(prop.value)?).unwrap_or(EMPTY_REVEAL);
                target.hash(&mut hasher);
            }
            GLASS_WAVE => wave = prop.value,
            CONTENT_INSETS => edges = insets(values, prop.value)?,
            38..=40 | 290 => {}
            STEPS if matches!(kind, Kind::Segments | Kind::StepSlider) => {
                let (count, titled) = steps(values, prop.value)?;
                style.leaf.width = count as f64;
                style.set_flag(flag::TITLED, titled);
                style_touched = true;
                if kind == Kind::Segments {
                    prop.key.hash(&mut hasher);
                    hash_value(values, prop.value, &mut hasher, 0)?;
                }
            }
            _ if style.apply(prop.key, v) => {
                style_touched = true;
                if prop.key == super::style::key::TRUNCATION {
                    prop.key.hash(&mut hasher);
                    hash_value(values, prop.value, &mut hasher, 0)?;
                }
            }
            _ if !affects_layout(prop.key) => {}
            _ => {
                prop.key.hash(&mut hasher);
                hash_value(values, prop.value, &mut hasher, 0)?;
            }
        }
    }
    pose.flips |= matches!(kind, Kind::Toggle | Kind::StepSlider | Kind::Progress) || kind == Kind::Slider && !is_vertical;
    paint.insets = match kind {
        Kind::Image => style.padding != Insets::default(),
        Kind::Divider
        | Kind::Spinner
        | Kind::Svg
        | Kind::Media
        | Kind::Segments
        | Kind::Toggle
        | Kind::Progress
        | Kind::ColorPicker => true,
        Kind::Slider => !is_vertical && !(has_width && is_line),
        _ => false,
    };
    if kind == Kind::Svg {
        let picture = session.document().vectors().get(paint.vector as usize);
        style.leaf = picture.map_or_else(Size::default, |p| Size {
            width: p.width as f64,
            height: p.height as f64,
        });
        style_touched = true;
    }
    if kind == Kind::GlassWave {
        let (height, disc) = shapes::wave(values, wave)?;
        style.leaf.height = height;
        style.set_flag(flag::DISC, disc);
        style_touched = true;
    }
    if kind == Kind::ChartLegend && legend.is_none() {
        legend = Some(Legend::default());
    }
    let mut effects = if has_effects {
        Effects::read_for(session, theme, kind, props, limits)?
    } else {
        None
    };
    if let Some(mut tilt) = tilt {
        tilt.reference = tilt.reference.or((name != NIL).then_some(name));
        effects.get_or_insert_default().extra_mut().tilt = Some(std::sync::Arc::new(tilt));
    }
    if loading_chart.is_some() {
        effects.get_or_insert_default().loading_chart = loading_chart;
    }
    paint.apply_effects(effects.as_ref());
    Ok(Described {
        transition,
        matched_id,
        effects,
        style,
        style_touched,
        content: hasher.finish(),
        font: font.finish(),
        value,
        insets: edges,
        paint,
        pose,
        legend,
        name,
        target,
    })
}

pub(crate) fn label(text: &str) -> Option<u32> {
    if text.is_empty() {
        return None;
    }
    let mut hasher = WordHasher::default();
    loom_strings::canonical(text).hash(&mut hasher);
    Some((hasher.finish() % EMPTY_REVEAL as u64) as u32)
}

pub(super) fn steps(values: Values<'_>, value: Value) -> Result<(usize, bool)> {
    let Value::List(range) = value else {
        return Ok((0, false));
    };
    let items = values.list(range)?;
    let mut titled = false;
    for &item in items {
        titled |= match item {
            Value::Record(id) => {
                let mut found = false;
                for &key in values.record(id)?.0 {
                    found |= values.string(key)? == "title";
                }
                found
            }
            _ => true,
        };
    }
    Ok((items.len(), titled))
}

pub(super) fn hash_value(values: Values<'_>, value: Value, into: &mut impl Hasher, depth: usize) -> Result<()> {
    if depth > 128 {
        return Err(Error::Limit("value depth"));
    }
    std::mem::discriminant(&value).hash(into);
    match value {
        Value::Null => {}
        Value::Bool(v) => v.hash(into),
        Value::Int(v) => v.hash(into),
        Value::Double(v) => v.to_bits().hash(into),
        Value::String(id) => values.string(id)?.hash(into),
        Value::List(range) => {
            range.count.hash(into);
            for &item in values.list(range)? {
                hash_value(values, item, into, depth + 1)?;
            }
        }
        Value::Record(id) => {
            let (keys, items) = values.record(id)?;
            keys.len().hash(into);
            for (&key, &item) in keys.iter().zip(items) {
                values.string(key)?.hash(into);
                hash_value(values, item, into, depth + 1)?;
            }
        }
        Value::Spans(id) => {
            let spans = values.spans(id)?;
            values.string(spans.text)?.hash(into);
            spans.runs.len().hash(into);
            for run in spans.runs {
                (run.location, run.length).hash(into);
                hash_value(values, run.attributes, into, depth + 1)?;
            }
        }
    }
    Ok(())
}

pub fn fingerprint(values: Values<'_>, value: Value) -> Result<u64> {
    let mut hasher = WordHasher::default();
    hash_value(values, value, &mut hasher, 0)?;
    Ok(hasher.finish())
}

#[inline]
pub(crate) fn fingerprint_int(value: i64) -> u64 {
    let mut hasher = WordHasher::default();
    std::mem::discriminant(&Value::Int(0)).hash(&mut hasher);
    value.hash(&mut hasher);
    hasher.finish()
}

#[inline]
pub(crate) fn fingerprint_str(value: &str) -> u64 {
    let mut hasher = WordHasher::default();
    std::mem::discriminant(&Value::String(crate::model::StringId(0))).hash(&mut hasher);
    value.hash(&mut hasher);
    hasher.finish()
}

pub fn plain_text(values: Values<'_>, value: Value) -> Result<String> {
    let mut out = String::new();
    plain_text_into(values, value, &mut out)?;
    Ok(out)
}

pub fn span_text<'a>(values: Values<'a>, item: Value) -> Result<std::borrow::Cow<'a, str>> {
    let text = match item {
        Value::Record(id) => {
            let (keys, fields) = values.record(id)?;
            let mut found = Value::Null;
            for (&key, &field) in keys.iter().zip(fields) {
                if values.string(key)? == "text" {
                    found = field;
                }
            }
            found
        }
        other => other,
    };
    if let Value::String(id) = text
        && let part = values.string(id)?
        && part.len() <= crate::values::STRING_BYTES
    {
        return Ok(part.into());
    }
    values.text(text).map(Into::into)
}

fn plain_text_into(values: Values<'_>, value: Value, out: &mut String) -> Result<()> {
    let items = match value {
        Value::Spans(id) => {
            out.push_str(values.string(values.spans(id)?.text)?);
            return Ok(());
        }
        Value::List(range) => values.list(range)?,
        _ => return Ok(()),
    };
    for &item in items.iter().take(MAX_SPANS) {
        out.push_str(&span_text(values, item)?);
        if out.len() > crate::values::STRING_BYTES {
            return Err(Error::Limit("span text"));
        }
    }
    Ok(())
}

fn spoiler_line_limit(values: Values<'_>, props: &[EvaluatedProperty]) -> Result<usize> {
    let lines = last(props, &[LINE_LIMIT]).and_then(|n| values.double(n)).unwrap_or_default() as usize;
    if lines > 0
        && matches!(last(props, &[super::style::key::TRUNCATION]), Some(Value::String(id))
            if matches!(values.string(id)?, "head" | "start" | "middle"))
    {
        return Ok(0);
    }
    Ok(lines)
}

fn hidden_words(session: &Session<'_>, instance: u32, props: &[EvaluatedProperty], laid: &super::host_text::HostTextCache) -> Result<u16> {
    let values = session.values();
    if super::host_text::host_text_ref(props, values).is_some_and(|(name, generation)| laid.covers_words(name, generation)) {
        return Ok(side::HIDDEN_WORDS);
    }
    let flags = |v: Values<'_>, spans| -> Result<u16> {
        let spoiler = |item| v.truth(v.lookup(item, "spoiler")?);
        let object = |item| -> Result<bool> {
            Ok(v.lookup(item, "image")? != Value::Null || v.lookup(item, "emoji")? != Value::Null)
        };
        match spans {
            Value::List(items) => {
                let items = v.list(items)?;
                for (i, &item) in items.iter().take(MAX_SPANS).enumerate() {
                    if !spoiler(item)? {
                        continue;
                    }
                    let mut lines = spoiler_line_limit(values, props)?;
                    if lines == 0 { return Ok(side::HIDDEN_WORDS) }
                    for &part in &items[..i] {
                        if object(part)? { break }
                        lines -= span_text(v, part)?.matches('\n').take(lines).count();
                        if lines == 0 { return Ok(side::WORDS) }
                    }
                    return Ok(side::HIDDEN_WORDS);
                }
                Ok(0)
            }
            Value::Spans(id) if crate::builtins::spans::rich::flags(v, spans)?[1] => {
                let lines = spoiler_line_limit(values, props)?;
                if lines == 0 { return Ok(side::HIDDEN_WORDS) }
                let rich = v.spans(id)?;
                let text = v.string(rich.text)?;
                let Some((at, _)) = text.match_indices('\n').nth(lines - 1) else { return Ok(side::HIDDEN_WORDS) };
                let end = crate::builtins::text::utf16_count(&text[..at]) as u32;
                for run in rich.runs {
                    if run.location <= end && (spoiler(run.attributes)? || object(run.attributes)?) {
                        return Ok(side::HIDDEN_WORDS);
                    }
                }
                Ok(side::WORDS)
            }
            _ => Ok(0),
        }
    };
    let raw = flags(values, last(props, &[SPANS]).unwrap_or(Value::Null))?;
    let Some(style) = last(props, &[MARKDOWN]) else { return Ok(raw) };
    if raw == side::HIDDEN_WORDS || matches!(style, Value::Null | Value::Bool(false)) {
        return Ok(raw);
    }
    let (text, spans) = content(values, Kind::Text, props)?;
    if raw == 0 && !text.contains("||") {
        return Ok(0);
    }
    values.with_markdown_runs(style, text, spans, || session.protected_ancestor(instance), |_, spans, values| flags(values, spans))?
}

fn last(props: &[EvaluatedProperty], keys: &[u16]) -> Option<Value> {
    props
        .iter()
        .rev()
        .find(|p| p.action.is_none() && keys.contains(&p.key))
        .map(|p| p.value)
}

pub(crate) fn is_field(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::SearchField | Kind::TokenField | Kind::TimePicker | Kind::CodeField | Kind::KeyEntry
    )
}

pub(super) fn writes_text(kind: Kind) -> bool {
    matches!(kind, Kind::Text | Kind::TextField)
}

fn watched(
    kind: Kind,
    props: &[EvaluatedProperty],
    values: Values<'_>,
    effects: Option<&Effects>,
) -> Result<Option<crate::display::Watched>> {
    use crate::display::Watched;
    let style = match last(props, &[149]) {
        Some(Value::Null) => String::new(),
        Some(value) => values.text(value)?,
        None => return Ok(None),
    };
    Ok(match kind {
        Kind::Text if style == "textMorph" || last(props, &[131]).is_some_and(|v| v != Value::Null) => None,
        Kind::Text => Some(Watched::Text {
            style: style.into(),
            text: content(values, kind, props)?.0.into(),
        }),
        Kind::Image | Kind::Scroll | Kind::HScroll | Kind::List | Kind::HList => None,
        _ if kind.transparent() => None,
        _ => Some(Watched::Children {
            style: style.into(),
            animation: effects
                .and_then(|effects| effects.motions.as_ref())
                .map_or(0., |motions| motions.duration),
        }),
    })
}

pub fn content(values: Values<'_>, kind: Kind, props: &[EvaluatedProperty]) -> Result<(String, Value)> {
    let mut text = String::new();
    let spans = content_into(values, kind, props, &mut text)?;
    Ok((text, spans))
}

fn content_into(values: Values<'_>, kind: Kind, props: &[EvaluatedProperty], text: &mut String) -> Result<Value> {
    text.clear();
    let mut spans = Value::Null;
    for prop in props.iter().filter(|p| p.action.is_none()) {
        match prop.key {
            TEXT => values.write_text(prop.value, text)?,
            BINDING if writes_text(kind) || is_field(kind) => values.write_text(prop.value, text)?,
            SPANS => {
                spans = prop.value;
                text.clear();
            }
            _ => {}
        }
    }
    if text.is_empty() && !matches!(spans, Value::Null) {
        plain_text_into(values, spans, text)?;
    }
    Ok(spans)
}

fn bound_search_query(session: &Session<'_>, props: &[EvaluatedProperty]) -> Option<String> {
    let binding = props.iter().find(|prop| prop.key == BINDING).and_then(|prop| prop.binding)?;
    let value = session.state().get(binding.0 as usize)?;
    let text = session.values().text(*value).ok()?;
    Some(crate::controls::search::query(&text).to_owned())
}

fn hidden(session: &Session<'_>, instance: u32, props: &[EvaluatedProperty]) -> Result<crate::display::Hidden> {
    let values = session.values();
    let (text, spans) = content(values, Kind::Text, props)?;
    crate::display::Hidden::read(values, last(props, &[MARKDOWN]).unwrap_or(Value::Null), text, spans, || session.protected_ancestor(instance))
}

impl PageLayout {
    pub fn tab_pressed(&self) -> bool {
        self.tabs.is_held()
    }

    pub fn holds_tab(&self) -> bool {
        self.tabs.grabs()
    }

    pub(crate) fn uncover(&mut self, session: &Session<'_>, instance: u32, time: f64) -> Result<()> {
        let item = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = item.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        let e = self.element(instance as usize).ok_or(Error::InvalidReference)?;
        self.uncovered_texts.begin(e, hidden(session, instance, props)?, time);
        Ok(())
    }

    pub(crate) fn uncover_text(&mut self, session: &Session<'_>, id: crate::identity::InstanceId, since: Option<f64>) -> Result<bool> {
        self.ensure_by_identity();
        let Some(e) = self.live(id) else { return Ok(false) };
        if let (Some(since), Some(instance)) = (since, self.instance(e)) {
            self.uncover(session, instance, since)?;
        }
        Ok(self.is_uncovered(e))
    }

    pub fn content(&self, session: &Session<'_>, instance: u32) -> Result<(String, Value)> {
        let mut text = String::new();
        let spans = self.content_into(session, instance, &mut text)?;
        Ok((text, spans))
    }

    pub fn content_into(&self, session: &Session<'_>, instance: u32, text: &mut String) -> Result<Value> {
        let instance = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = instance.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        let kind = Kind::from_code(instance.kind).unwrap_or(Kind::Group);
        let spans = content_into(session.values(), kind, props, text)?;
        if (is_field(kind) || kind == Kind::TextField) && !self.drafts.is_empty() {
            let field = DraftField::key(session.values(), instance.identity, props);
            if let Some(draft) = self.drafts.iter().find(|draft| draft.field.matches(&field))
                && (kind != Kind::SearchField
                    || !props.iter().any(|p| p.key == BINDING && p.binding.is_some())
                    || !draft.search_binding_stale
                        && draft.search_binding.as_deref().unwrap_or_else(|| crate::controls::search::query(&draft.text))
                            == crate::controls::search::query(text))
            {
                text.clone_from(&draft.text);
            }
        }
        Ok(spans)
    }

    pub(crate) fn names_draft(&self, session: &Session<'_>, instance: u32) -> Result<bool> {
        let instance = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = instance.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        Ok(matches!(DraftField::key(session.values(), instance.identity, props), DraftField::Named(_)))
    }

    pub(crate) fn keep_draft(&mut self, session: &Session<'_>, instance: u32, text: &str) -> Result<Option<String>> {
        let instance = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = instance.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        let field = DraftField::of(session.values(), instance.identity, props);
        let name = if let DraftField::Named(name) = &field { Some(name.clone()) } else { None };
        let search_binding = (Kind::from_code(instance.kind) == Some(Kind::SearchField))
            .then(|| crate::controls::search::query(text).to_owned());
        self.searches.measured = None;
        match self.drafts.iter_mut().find(|draft| draft.field == field) {
            Some(draft) => {
                text.clone_into(&mut draft.text);
                draft.search_binding = search_binding;
                draft.search_binding_stale = false;
            }
            None => self.drafts.push(Draft {
                field,
                text: text.to_owned(),
                search_binding,
                search_binding_stale: false,
            }),
        }
        Ok(name)
    }

    pub(crate) fn take_drafts(&mut self, session: &Session<'_>, given: Vec<Draft>) -> bool {
        let search_bindings: Vec<_> = session
            .instances()
            .iter()
            .filter_map(|item| {
                (Kind::from_code(item.kind) == Some(Kind::SearchField)).then_some(item)
            })
            .filter_map(|item| {
                let props = item.properties.slice(session.properties())?;
                Some((DraftField::of(session.values(), item.identity, props), bound_search_query(session, props)?))
            })
            .collect();
        let mut given = given;
        for draft in &mut given {
            if let Some((_field, binding)) = search_bindings.iter().find(|(field, _)| *field == draft.field) {
                draft.search_binding_stale |= crate::controls::search::query(&draft.text) != binding;
                if !draft.search_binding_stale
                    && let Some(previous) = self.drafts.iter().find(|old| old.field == draft.field)
                {
                    draft.search_binding_stale = (previous.search_binding_stale
                        || previous.search_binding.as_deref().is_some_and(|old| old != binding))
                        && previous.text == draft.text;
                }
                draft.search_binding = Some(binding.clone());
            }
        }
        let is_replaced = |draft: &Draft| match draft.field {
            DraftField::Private(..) => false,
            DraftField::Named(_) => given.iter().any(|new| new.field == draft.field),
            DraftField::Nameless(id) => self.given_drafts.contains(&id) || given.iter().any(|new| new.field == draft.field),
        };
        let (old, own): (Vec<_>, Vec<_>) = std::mem::take(&mut self.drafts).into_iter().partition(is_replaced);
        self.drafts = own;
        self.given_drafts = given.iter().filter_map(|draft| if let DraftField::Nameless(id) = draft.field { Some(id) } else { None }).collect();
        let changed = |field: &DraftField| old.iter().find(|draft| draft.field == *field) != given.iter().find(|draft| draft.field == *field);
        let mut changes = false;
        for item in session.instances() {
            let is_typed = Kind::from_code(item.kind).is_some_and(|kind| is_field(kind) || kind == Kind::TextField);
            let Some(props) = item.properties.slice(session.properties()).filter(|_| is_typed) else { continue };
            let element = self.live(item.identity).filter(|_| changed(&DraftField::of(session.values(), item.identity, props)));
            if let Some(element) = element {
                self.layout.tree.invalidate_from(element);
                changes = true;
            }
        }
        self.drafts.extend(given);
        changes
    }

    pub(crate) fn dusts_words(&self, e: u32) -> bool {
        !self.native_loops && self.covers_words(e)
    }

    pub(crate) fn covers_words(&self, e: u32) -> bool {
        self.bound[e as usize].side & side::HIDDEN_WORDS != 0 && self.uncovered(e) < 1.
    }

    pub(crate) fn words_past_last_line(&self, e: u32) -> bool {
        self.bound[e as usize].side & side::PAST_LAST_LINE != 0
    }

    pub fn indents_from_right(&self, e: u32) -> bool {
        self.layout.tree.n(e).has(bit::RTL) && !self.paint(e).natural
    }

    pub fn text_spot(&self, session: &Session<'_>, instance: u32, point: Point) -> Result<Option<TextSpot>> {
        let item = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = item.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        if Kind::from_code(item.kind) != Some(Kind::Text)
            || crate::controls::field_capture::uses_host_text(item.kind, props, session.values())?
        {
            return Ok(None);
        }
        let e = self.element(instance as usize).ok_or(Error::InvalidReference)?;
        let (text, spans) = content(session.values(), Kind::Text, props)?;
        let (frame, padding) = (self.layout.tree.n(e).frame, self.insets(e));
        let ink = self.paint(e).foreground;
        let ink = if ink.is_none() { self.inherited_ink(e, NIL, ink) } else { ink };
        session.prepare_text_palette(&self.theme);
        Ok(Some(TextSpot {
            color: self.theme.color(ink, "text"),
            layout: self.shape(),
            press_index: None,
            instance,
            text,
            spans,
            inner: Frame {
                x: padding.leading,
                y: padding.top,
                width: (frame.width - padding.horizontal()).max(0.),
                height: (frame.height - padding.vertical()).max(0.),
            },
            align: self.text_align(e),
            natural: self.paint(e).natural,
            indents_from_right: self.indents_from_right(e),
            uncovered: if self.is_uncovered(e) { 1. } else { 0. },
            point,
        }))
    }

    /// None for a text whose string isn't what is shown: a counter, a rolling number, a text of the host.
    pub fn searched_text(&self, session: &Session<'_>, instance: u32) -> Result<Option<SearchedText>> {
        const ROLL: u16 = 173;
        let item = session.instances().get(instance as usize).ok_or(Error::InvalidReference)?;
        let props = item.properties.slice(session.properties()).ok_or(Error::InvalidReference)?;
        let e = self.element(instance as usize).ok_or(Error::InvalidReference)?;
        let values = session.values();
        let is_set = |key| last(props, &[key]).is_some_and(|value| value != Value::Null);
        if self.layout.tree.style(e).has(super::style::flag::COUNTER)
            || is_set(ROLL)
            || crate::controls::field_capture::uses_host_text(item.kind, props, values)?
        {
            return Ok(None);
        }
        let ink = self.paint(e).foreground;
        let ink = if ink.is_none() { self.inherited_ink(e, NIL, ink) } else { ink };
        if self.theme.color(ink, "text")[3] <= 0. {
            return Ok(Some(SearchedText { text: String::new(), covered: Vec::new(), replaced: Vec::new(), limited: false }));
        }
        let (text, covered, replaced) = hidden(session, instance, props)?.into_parts();
        let limited = last(props, &[LINE_LIMIT]).and_then(|n| values.double(n)).is_some_and(|lines| lines >= 1.);
        Ok(Some(SearchedText { text, covered, replaced, limited }))
    }

    pub fn text_size<H: TextHost>(
        &self,
        session: &Session<'_>,
        host: &mut H,
        e: u32,
        width: f64,
    ) -> Result<Size> {
        let mut measurer = PageMeasurer {
            native: self.native_loops,
            frames_only: self.frames_only,
            compact: self.theme.compact,
            segment_widths: None,
            session,
            bound: &self.bound,
            host_texts: &self.host_texts,
            host_text_layouts: &self.host_text_layouts,
            fields: self.fields,
            host,
            failure: None,
        };
        measurer.answer(&self.layout.tree, e, width).map(|answer| answer.size)
    }

    pub(crate) fn invalidate_host_texts(
        &mut self,
        session: &Session<'_>,
        mut matches: impl FnMut(&str) -> bool,
    ) -> Vec<u32> {
        let mut changed = Vec::new();
        let properties = session.properties();
        let values = session.values();
        for (index, item) in session.instances().iter().enumerate() {
            if item.kind != Kind::Text as u8 {
                continue;
            }
            let Some(props) = item.properties.slice(properties) else {
                continue;
            };
            let Some((name, generation)) = super::host_text::host_text_ref(props, values) else {
                continue;
            };
            if !matches(name) {
                continue;
            }
            if let Some(e) = self.element(index) {
                let words = if self.host_text_layouts.covers_words(name, generation) { side::HIDDEN_WORDS } else { 0 };
                let side = &mut self.bound[e as usize].side;
                *side = *side & !side::WORDS | words;
                self.layout.tree.m(e).bits |= bit::TEXT_STALE;
                self.layout.tree.invalidate(e);
                if let Ok(instance) = u32::try_from(index) {
                    changed.push(instance);
                }
            }
        }
        if !changed.is_empty() {
            self.laid = None;
        }
        changed
    }

    pub(super) fn set_outline(&mut self, next: Option<super::focus_outline::FocusOutline>) {
        if self.outline != next {
            self.outline = next;
            self.worn = self.worn.wrapping_add(1);
        }
    }

    pub fn wear(&mut self, theme: Theme, session: &Session<'_>) -> Result<()> {
        let theme = self.dressed(theme, session)?;
        self.defaults = Defaults::of(&theme);
        self.theme = theme;
        self.const_inks.clear();
        self.const_inks_gen = self.theme.generation();
        self.templates.clear(&mut self.layout.tree);
        self.worn += 1;
        self.layout.tree.reshape();
        if self.revision != session.revision() {
            self.dirty.all = true;
            return Ok(());
        }
        for index in 0..self.elements.len() {
            self.refresh(session, index)?;
        }
        Ok(())
    }

    pub fn serial(&self) -> u64 {
        self.serial
    }

    pub fn set_native_loops(&mut self, native: bool) {
        self.native_loops = native;
        self.answers.native = native;
    }

    pub fn set_host_insets(&mut self, insets: Option<[f64; 2]>) -> bool {
        let moved = self.host_insets != insets;
        if moved {
            self.host_insets = insets;
            self.laid = None;
            self.rested = None;
        }
        moved
    }

    pub(super) fn host_rows(&self, list: u32) -> Option<&HostRows> {
        self.host_rows.iter().find(|rows| rows.node == self.node(list))
    }

    pub(crate) fn set_spoken_row(&mut self, name: &str) -> bool {
        if self.spoken_row == name { return false; }
        name.clone_into(&mut self.spoken_row);
        self.rested = None;
        true
    }

    pub(crate) fn host_row_count(&self) -> usize {
        self.host_rows.len()
    }

    pub(crate) fn set_host_rows(&mut self, rows: Vec<HostRows>) -> bool {
        let changed = self.host_rows != rows;
        if changed {
            self.host_rows = rows;
            self.rested = None;
        }
        changed
    }

    pub(crate) fn first_scroll(&self, e: u32) -> Option<u32> {
        self.find_scroll(e, false)
    }

    fn find_scroll(&self, e: u32, fitting: bool) -> Option<u32> {
        let tree = &self.layout.tree;
        if fitting && tree.style(e).has(flag::HIDDEN) {
            return None;
        }
        match tree.n(e).kind {
            Kind::Scroll => Some(e),
            Kind::HScroll if fitting && tree.is_pager(e) => Some(e),
            Kind::Fits => Some(tree.chosen(e)).filter(|&c| c != NIL).and_then(|c| self.find_scroll(c, fitting)),
            _ => tree.children(e).iter().find_map(|&c| self.find_scroll(c, fitting)),
        }
    }

    fn collect_inset_scrolls(&self, root: u32, lists: &mut Vec<u32>) -> bool {
        let Some(e) = self.find_scroll(root, true) else { return false };
        let tree = &self.layout.tree;
        if tree.is_pager(e) {
            for &page in tree.children(e) {
                self.collect_inset_scrolls(page, lists);
            }
            true
        } else {
            lists.push(e);
            false
        }
    }

    fn apply_host_insets(&mut self, session: &Session<'_>) -> bool {
        if self.root == NIL || self.host_insets.is_none() && self.inset_scrolls.is_empty() {
            return false;
        }
        let mut lists = std::mem::take(&mut self.inset_scrolls);
        lists.clear();
        let pager = self.collect_inset_scrolls(self.root, &mut lists);
        lists.retain(|&e| {
            let index = self.bound[e as usize].instance as usize;
            let props = session.instances().get(index).and_then(|i| i.properties.slice(session.properties()));
            !props.unwrap_or_default().iter().any(|p| p.key == CONTENT_INSETS)
        });
        self.inset_scrolls = lists;
        if !pager { self.fit_host_insets(false); }
        pager
    }

    fn fit_host_insets(&mut self, pager: bool) -> bool {
        let [top, bottom] = self.host_insets.unwrap_or_default();
        let mut changed = false;
        for &e in &self.inset_scrolls {
            let top = if pager && self.frame_in_page(e).y >= 1. { 0. } else { top };
            let scroll = self.layout.tree.own_scroll(e);
            if [scroll.inset_top, scroll.inset_bottom] != [top, bottom] {
                [scroll.inset_top, scroll.inset_bottom] = [top, bottom];
                self.layout.tree.invalidate(e);
                changed = true;
            }
        }
        changed
    }

    pub fn set_wallpaper(&mut self, wallpaper: HostWallpaper, phase: i64) {
        if self.wallpaper.0 != wallpaper || self.wallpaper.1 != phase {
            self.wallpaper = (wallpaper, phase);
            self.worn += 1;
        }
    }

    pub fn set_gradient_space(&mut self, name: &str, space: Option<GradientSpace>) {
        use crate::display::GradientSource::Ramp;
        match space {
            Some(space) => {
                if matches!(self.spaces.get(name), Some(Ramp(old)) if old == &space) { return }
                self.spaces.insert(name.into(), Ramp(space));
            }
            None if self.spaces.remove(name).is_none() => return,
            None => {}
        }
        self.worn += 1;
    }

    pub fn move_gradient_space(&mut self, name: &str, offset: f64) {
        if let Some(crate::display::GradientSource::Ramp(space)) = self.spaces.get_mut(name)
            && space.offset != offset
        {
            space.offset = offset;
            self.worn += 1;
        }
    }

    pub fn point_at(&mut self, point: Option<[f64; 2]>) -> bool {
        self.point_at_in_scene(point, None)
    }

    pub(crate) fn point_at_in_scene(
        &mut self,
        point: Option<[f64; 2]>,
        scene: Option<&Scene>,
    ) -> bool {
        let previous = self.tilts.point();
        let tilted = self.tilts.point_at(point);
        let changed = self.pointer_touches(previous, self.tilts.point(), tilted, scene);
        self.worn += u64::from(changed);
        changed
    }

    pub(crate) fn hears_pointer(&self, point: [f64; 2], scene: Option<&Scene>) -> bool {
        self.pointer_touches(self.tilts.point(), self.tilts.heard(Some(point)), true, scene)
    }

    fn pointer_touches(
        &self,
        previous: Option<[f64; 2]>,
        point: Option<[f64; 2]>,
        tilted: bool,
        scene: Option<&Scene>,
    ) -> bool {
        previous != point
            && ((tilted
                && !self.tilts.is_empty()
                && scene.is_none_or(|scene| scene.tilt_pointer_changed(self, previous, point)))
                || (self.effects.has_pies()
                    && scene.is_none_or(|scene| scene.pie_pointer_changed(self, previous, point))))
    }

    pub(crate) fn content_print(&self, e: u32) -> u64 {
        self.bound[e as usize].content
    }

    pub(crate) fn redraw(&mut self) {
        self.worn += 1;
    }

    pub(crate) fn viewport(&self) -> Size {
        self.laid.map_or_else(
            || {
                let frame = self.layout.tree.n(self.root).frame;
                Size { width: frame.width, height: frame.height }
            },
            |key| Size {
                width: f64::from_bits(key.numbers[3]),
                height: f64::from_bits(key.numbers[4]),
            },
        )
    }

    pub(crate) fn stamp(&self) -> [u64; 5] {
        let edits = self.layout.tree.scroll_print();
        [self.serial, self.look, self.worn, edits, self.passes]
    }

    pub(crate) fn matches_scene_layout(&self, [serial, look, _, _, passes]: [u64; 5]) -> bool {
        (self.serial, self.look, self.passes) == (serial, look, passes)
    }

    pub(crate) fn shape(&self) -> [u64; 3] {
        [self.serial, self.revision, self.layout.tree.shape()]
    }

    pub(super) fn layout_key(&self, viewport: Size) -> LayoutKey {
        let layout = &self.layout;
        LayoutKey {
            revision: self.revision,
            numbers: [
                layout.scale,
                layout.interface_scale,
                layout.resize_margin,
                viewport.width,
                viewport.height,
            ]
            .map(f64::to_bits),
            flags: [
                layout.fractional_frames,
                layout.visible_resize_only,
                layout.visible_reflow_only,
                layout.right_to_left,
                layout.holds_hidden_pages,
            ],
        }
    }

    pub(super) fn rest(&self, session: &Session<'_>, viewport: Size) -> Rest {
        let layout = &self.layout;
        let flags = [
            layout.fractional_frames,
            layout.visible_resize_only,
            layout.visible_reflow_only,
            layout.right_to_left,
            layout.holds_hidden_pages,
        ];
        let numbers = [
            layout.scale,
            layout.interface_scale,
            layout.resize_margin,
            self.row_keep.unwrap_or(f64::NEG_INFINITY),
            viewport.width,
            viewport.height,
        ];
        Rest {
            revision: session.revision(),
            edits: [
                layout.tree.scroll_print(),
                layout.arrange_count as u64,
                layout.move_count as u64,
            ],
            numbers: numbers.map(f64::to_bits),
            flags,
        }
    }

    pub(super) fn is_calm(&self) -> bool {
        let layout = &self.layout;
        self.root != NIL
            && layout.tree.boundaries.is_empty()
            && layout.deferred.is_empty()
            && layout.tree.n(self.root).bits & bit::PENDING == 0
    }

    pub fn pose(&self, e: u32) -> Pose {
        let mut pose = self.poses.get(&e).copied().unwrap_or_default();
        if self.layout.tree.n(e).has(bit::MIRRORED) {
            pose.offset[0] = -pose.offset[0];
        }
        pose
    }

    pub fn shifted_frame(&self, e: u32) -> Frame {
        let (frame, [x, y]) = (self.layout.tree.n(e).frame, self.pose(e).offset);
        Frame { x: frame.x + x, y: frame.y + y, ..frame }
    }

    pub fn root(&self) -> u32 {
        self.root
    }

    pub fn element(&self, instance: usize) -> Option<u32> {
        self.elements.get(instance).copied()
    }

    pub(crate) fn instance_of(&self, element: u32) -> u32 {
        self.bound[element as usize].instance
    }

    fn blend_path(&self, element: u32) -> Option<&crate::document::BlendPath> {
        let paths = self.blend_paths.as_deref()?;
        if paths.is_empty() { return None; }
        paths.get(self.bound.get(element as usize)?.node as usize)
    }

    pub fn contains_blend(&self, element: u32) -> bool {
        self.blend_path(element).is_some_and(|path| path.blends)
    }

    pub(crate) fn lists_children(&self, element: u32) -> bool {
        self.lists_children && !self.blend_path(element).is_some_and(|path| path.holds_cut)
    }

    pub(super) fn node(&self, element: u32) -> u32 {
        self.bound[element as usize].node
    }

    pub(crate) fn row_key(&self, list: u32, row: u32) -> Option<u64> {
        self.keys.get(&list)?.1.get(row as usize).copied()
    }

    pub(crate) fn holds_row_key(&self, list: u32, key: u64) -> bool {
        self.keys.get(&list).is_some_and(|(_, keys)| keys.contains(&key))
    }

    pub fn morphs_text(&self, element: u32) -> bool {
        self.bound.get(element as usize).is_some_and(|bound| {
            bound.side & side::TEXT_MORPH != 0
                && (bound.side & side::WATCHED == 0 || self.text_morph(element).is_some_and(|morph| !morph.streams))
        })
    }

    pub fn scroll_elements(&self) -> &[u32] { &self.scrolls }

    pub fn identity(&self, element: u32) -> InstanceId {
        self.bound[element as usize].identity
    }

    pub(crate) fn view(&self, element: u32) -> View {
        View { element, id: self.identity(element) }
    }

    pub(crate) fn has(&self, view: View) -> bool {
        self.layout.tree.is_live(view.element) && self.identity(view.element) == view.id
    }

    pub(crate) fn mark_texts(&mut self, mut marked: Vec<(InstanceId, MarkedText, Vec<Frame>)>) -> bool {
        for (id, text, rects) in marked.iter_mut().filter(|(_, _, rects)| !rects.is_empty()) {
            let same = self.marked.iter().find(|(old_id, old, shown)| old_id == id && old.stamp != 0 && shown == rects);
            text.stamp = match same {
                Some((_, old, _)) => old.stamp,
                None => {
                    self.marked_stamp = self.marked_stamp.wrapping_add(1).max(1);
                    self.marked_stamp
                }
            };
        }
        if self.marked == marked {
            return false;
        }
        let old = std::mem::replace(&mut self.marked, marked);
        let changed = |list: &[(InstanceId, MarkedText, Vec<Frame>)], other: &[(InstanceId, MarkedText, Vec<Frame>)]| {
            list.iter().filter(|mark| !other.contains(mark)).map(|mark| mark.0).collect::<Vec<_>>()
        };
        for id in changed(&old, &self.marked).into_iter().chain(changed(&self.marked, &old)) {
            if let Some(e) = self.live(id) {
                self.repaint(e);
            }
        }
        true
    }

    fn mark(&self, e: u32) -> Option<&(InstanceId, MarkedText, Vec<Frame>)> {
        if self.marked.is_empty() {
            return None;
        }
        let identity = self.identity(e);
        self.marked.iter().find(|(id, _, _)| *id == identity)
    }

    pub fn marked_text(&self, e: u32) -> Option<MarkedText> {
        self.mark(e).map(|(_, text, _)| *text)
    }

    pub fn marked_rects(&self, e: u32) -> &[Frame] {
        self.mark(e).map_or(&[], |(_, _, rects)| rects)
    }

    pub(crate) fn live(&self, id: InstanceId) -> Option<u32> {
        if self.by_identity_synced {
            return self.by_identity.get(&id).copied();
        }
        if let Some(&e) = self.lists.iter().find(|&&e| self.bound[e as usize].identity == id) {
            return Some(e);
        }
        self.elements
            .iter()
            .copied()
            .find(|&e| self.bound[e as usize].identity == id)
    }

    pub(crate) fn ensure_by_identity(&mut self) {
        if self.by_identity_synced {
            return;
        }
        self.by_identity.clear();
        self.by_identity.reserve(self.elements.len());
        for &e in &self.elements {
            self.by_identity.insert(self.bound[e as usize].identity, e);
        }
        self.by_identity_synced = true;
    }

    pub fn is_hidden(&self, mut e: u32) -> bool {
        let tree = &self.layout.tree;
        while e != NIL && !tree.style(e).has(flag::HIDDEN) {
            e = tree.n(e).parent;
        }
        e != NIL
    }

    pub(crate) fn lies_in(&self, mut e: u32, ancestor: u32) -> bool {
        while e != NIL && e != ancestor {
            e = self.layout.tree.n(e).parent;
        }
        e != NIL
    }

    pub fn instance(&self, element: u32) -> Option<u32> {
        self.bound.get(element as usize).map(|b| b.instance)
    }

    pub(crate) fn note(&mut self, session: &Session<'_>) {
        let revision = session.revision();
        let noted = std::mem::replace(&mut self.dirty.revision, revision);
        if noted == revision || self.dirty.all {
            return;
        }
        let animates = session.animation_ms() != 0;
        let animated = std::mem::replace(&mut self.dirty.animates, animates) || animates;
        if noted != self.revision && (animated || self.dirty.some.len() + self.dirty.moved.len() > self.elements.len()) {
            self.dirty.all = true;
            return;
        }
        let next = noted + 1 == revision && self.revision != 0;
        let moved = match session.changed() {
            Some(changed) if next && !self.dirty.rows => return self.dirty.some.extend_from_slice(changed),
            Some(changed) if next => changed,
            None if self.revision != 0 && let Some(news) = session.rearranged_since(noted) => &news.dirty,
            None if next && let Some(altered) = session.altered() => altered,
            _ => {
                self.dirty.all = true;
                return;
            }
        };
        let elements = &self.elements;
        let known = self.dirty.some.drain(..).map(|index| elements[index as usize]);
        self.dirty.elements.extend(known);
        self.dirty.moved.extend(moved.iter().map(|&at| session.instances()[at as usize].identity));
        self.dirty.rows = true;
    }

    pub(super) fn is_all_dirty(&self) -> bool {
        self.dirty.all
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn has_relearned(&self) -> bool {
        self.relearned
    }

    pub(super) fn has_changes(&self) -> bool {
        self.flights.built || self.dirty.revision != self.revision
    }

    fn needs_list_scan(&self, session: &Session<'_>) -> bool {
        if self.dirty.all || !self.dirty.rows {
            return self.dirty.all;
        }
        let &[list] = self.lists.as_slice() else { return true };
        !session.is_only_lazy_list(self.identity(list))
    }

    pub(crate) fn learn(&mut self, session: &mut Session<'_>) -> Result<()> {
        self.note(session);
        if self.learned == session.revision() {
            return Ok(());
        }
        let mut fresh = Vec::new();
        let elements: &[u32] = if self.needs_list_scan(session) {
            fresh = session.instances().iter()
                .filter(|i| i.kind == Kind::ForEach as u8)
                .map(|i| i.identity)
                .filter(|&id| session.lazy_rows(id).is_some())
                .collect();
            &[]
        } else {
            self.lists.as_slice()
        };
        let known = elements.iter().map(|&e| self.bound[e as usize].identity);
        let lists = fresh.iter().copied().chain(known);
        for id in lists.clone() {
            let node = session.list_node(id).ok_or(Error::InvalidReference)?;
            let revision = match self.inputs.entry(node) {
                Entry::Occupied(known) => session.newest(known.get())?,
                Entry::Vacant(place) => session.newest(place.insert(session.row_inputs(id)?))?,
            };
            if self.facts.get(&id).is_some_and(|known| known.revision == revision) {
                continue;
            }
            let mut known = self.facts.remove(&id);
            let edits = session.row_edits(id)?;
            let (edit, covering, parts) = match edits {
                Some((edit, covering, parts)) => (Some(edit), Some(covering), Some(parts)),
                None => (None, None, None),
            };
            let in_place = session.is_edited_in_place(id);
            if let Some(known) = &mut known {
                let steady = session.environment_revision() <= known.revision;
                let changed = session.follow_facts(
                    id, &mut known.facts, parts.filter(|_| steady), &mut known.previous_heights,
                )?;
                known.revision = revision;
                let mut keeps_rows = in_place
                    && !changed
                    && known.facts.heights.is_empty()
                    && self.structural_animation == 0.0;
                if self.frames_only && keeps_rows && let Some(span) = covering
                    && let Some(list) = self.live(id) && self.layout.tree.is_lazy(list) {
                    let rows = self.layout.tree.rows_mut(list);
                    let mut reset = false;
                    let hinted = self.host_heights.iter().any(|(list, _)| *list == node);
                    for i in span.start..span.new_end.min(rows.count()) {
                        if rows.elements[i] == NIL && (hinted || is_measured(rows.heights[i])) {
                            rows.heights[i] = 0.;
                            rows.request_reflow(i, i, false);
                            reset = true;
                        }
                    }
                    if reset {
                        rows.invalidate_offsets();
                        keeps_rows = false;
                        self.laid = None;
                    }
                }
                if (changed || !edit.is_none_or(Edit::is_nothing) || in_place && self.frames_only && covering.is_some()) && !keeps_rows {
                    self.versions += 1;
                    self.relearned = true;
                    (known.in_place, known.version) = (in_place, self.versions);
                    known.edit = if in_place || !known.facts.heights.is_empty() { covering } else { edit };
                }
            }
            let learned = match known {
                Some(known) => known,
                None => {
                    self.versions += 1;
                    self.relearned = true;
                    let mut facts = RowFacts::default();
                    if let Some(buffers) = &mut self.row_buffers {
                        facts.keys = std::mem::take(&mut buffers.facts);
                    }
                    let mut previous_heights = PreviousHints::new();
                    session.follow_facts(id, &mut facts, None, &mut previous_heights)?;
                    Learned { facts, previous_heights, edit, in_place: false, revision, version: self.versions }
                }
            };
            if let Some(edit) = edit
                && (self.frames_only || self.entrances.observes())
                && let Some(&list) = self.lists.iter().find(|&&e| self.bound[e as usize].identity == id)
                && let Some((_, keys)) = self.keys.get(&list)
            {
                let tree = &self.layout.tree;
                let shown = tree.children(list).iter().map(|&row| tree.n(row).row as usize);
                self.entrances.edited(id, edit.inserted(keys, shown, &learned.facts.keys));
            }
            self.facts.insert(id, learned);
        }
        if self.facts.len() > fresh.len() + elements.len() {
            self.facts.retain(|id, _| lists.clone().any(|known| known == *id));
        }
        self.holds_headers = self.facts.values().any(|learned| !learned.facts.sticky.is_empty());
        self.learned = session.revision();
        Ok(())
    }

    fn matches(&self, instances: &[Instance], check_rows: bool) -> bool {
        self.elements.len() == instances.len()
            && self.elements.iter().zip(instances).all(|(&e, i)| {
                let index = i.row_index.unwrap_or(u32::MAX);
                self.bound[e as usize].identity == i.identity
                    && (!check_rows || index == u32::MAX || self.layout.tree.n(e).row == index)
            })
    }

    pub fn sync(&mut self, session: &Session<'_>) -> Result<()> {
        self.sync_with_bounds(session, true)
    }

    pub(super) fn sync_rows(&mut self, session: &Session<'_>) -> Result<()> {
        self.sync_with_bounds(session, false)
    }

    fn sync_with_bounds(&mut self, session: &Session<'_>, bounds: bool) -> Result<()> {
        self.game_queries = session.game_queries();
        self.physics_trust = session.trust();
        self.physics_heard = session.heard();
        self.limits = MotionLimits { draws_pins: self.limits.draws_pins, ..MotionLimits::of(session.trust()) };
        self.note(session);
        if self.revision == session.revision() {
            return Ok(());
        }
        if self.redress(session)? {
            self.defaults = Defaults::of(&self.theme);
            self.dirty.all = true;
        }
        let doc = session.document();
        let facts = doc.facts();
        let doc_tag = (doc.tree.nodes.len(), doc.tree.properties.len(), doc.vectors().len());
        if self.templates.sync_doc(&mut self.layout.tree, doc_tag) || self.revision == 0 {
            self.doc_has_targets = facts.doc_has_targets;
            self.matching.set_matches_views(facts.matches_views);
            self.entrances.set_names_views(facts.has_sinking_exits);
        }
        self.templates.sync_limits(&mut self.layout.tree, self.limits);
        if self.revision == 0 || self.const_inks_gen != self.theme.generation() {
            if self.revision != 0 {
                self.worn += 1;
            }
            self.const_inks.clear();
            self.const_inks_gen = self.theme.generation();
            self.templates.clear(&mut self.layout.tree);
        }
        if self.revision == 0 {
            self.blend_paths = Some(std::sync::Arc::clone(&facts.blend_paths));
            self.margins = Margins::read(session)?;
            self.margins.nearest = self.nearest_rows_only;
            self.layout.fractional_frames = self.margins.fractional;
            if let Some(duration) = self.margins.structural {
                self.structural_animation = duration;
            }
            self.pictures = doc.vectors().len();
            self.animates = facts.animates || self.host_animates;
        }
        let instances = session.instances();
        let all = self.dirty.all;
        let moved = all || self.dirty.rows || self.revision + 1 != session.revision();
        let news = self.rearranged(session);
        if news.is_none() && !all && !self.dirty.moved.is_empty() {
            self.ensure_by_identity();
            let by_identity = &self.by_identity;
            let known = self.dirty.moved.drain(..).filter_map(|id| by_identity.get(&id));
            self.dirty.elements.extend(known);
        }
        let same = !self.relearned && news.is_none() && (!moved || self.matches(instances, true));
        if moved && news.is_none() && instances.iter().any(|i| Kind::from_code(i.kind).is_none()) {
            return Err(Error::Unsupported("element kind"));
        }
        if bounds {
            self.layout.tree.begin_marks();
        } else {
            self.layout.tree.begin_unbounded_marks();
        }
        let reused_in_fresh = news.is_some_and(|n| n.reused_in_fresh);
        let joined = match news {
            Some(news) => {
                self.follow(session, news)?;
                true
            }
            None => false,
        };
        let kept = if all || self.revision + 1 != session.revision() {
            &[]
        } else {
            session.kept()
        };
        let opened = !same && !joined && self.elements.is_empty();
        if all || !same || self.dirty.rows || !self.dirty.some.is_empty() || !self.dirty.elements.is_empty() {
            self.look = session.revision();
        }
        self.movers.updates.restructured |= !same;
        if !same && !joined {
            self.adopt(instances, kept);
        }
        if all {
            for index in 0..instances.len() {
                self.refresh(session, index)?;
            }
        } else {
            for at in 0..self.dirty.some.len() {
                self.refresh(session, self.dirty.some[at] as usize)?;
            }
            for at in 0..self.dirty.elements.len() {
                let index = self.bound[self.dirty.elements[at] as usize].instance;
                if index != u32::MAX {
                    self.refresh(session, index as usize)?;
                }
            }
            if !joined && self.dirty.rows && self.movers.updates.records {
                let rev = session.revision() as u32;
                let has_motions = !self.movers.motions.is_empty();
                for at in 0..self.elements.len() {
                    let e = self.elements[at];
                    let b = self.bound[e as usize];
                    if b.described == rev {
                        continue;
                    }
                    let has_fx = b.side & side::EFFECTS != 0;
                    if has_fx
                        || b.side & (side::POSE | side::MATCHING) != 0
                        || self.paints[e as usize].insets
                        || (has_motions && self.movers.motions.contains_key(&e))
                    {
                        let owns = has_fx
                            && self.effects.get(&e).is_some_and(|effects| effects.motions.is_some());
                        self.record(e, owns);
                    }
                }
            }
        }
        if joined {
            let fresh = std::mem::take(&mut self.scratch.joined_fresh);
            let lists = std::mem::take(&mut self.scratch.joined_lists);
            let join_result = self.join(session, &fresh, &lists, reused_in_fresh);
            let target_result = if join_result.is_ok() {
                self.release();
                self.follow_targets(session, &fresh)
            } else {
                Ok(())
            };
            self.scratch.joined_fresh = fresh;
            self.scratch.joined_lists = lists;
            join_result?;
            target_result?;
        } else if !same {
            self.lists.clear();
            if opened {
                self.connect_fresh(session, 0..instances.len())?;
            } else {
                self.connect(session, kept)?;
            }
            self.release();
            self.find_targets(session, kept)?;
        }
        self.charts.cancel_hidden(&self.layout.tree);
        self.layout.tree.end_marks();
        self.dirty.some.clear();
        self.dirty.elements.clear();
        self.dirty.moved.clear();
        self.dirty.rows = false;
        self.dirty.all = false;
        self.relearned = false;
        self.revision = session.revision();
        Ok(())
    }

    fn layered(kind: Kind, paint: &Paint, effects: bool, still: bool, dynamic: bool) -> bool {
        match kind {
            Kind::Spacer => false,
            Kind::VStack | Kind::HStack | Kind::ZStack | Kind::List | Kind::HList
            | Kind::Grid | Kind::Wrap | Kind::Fits => !paint.background.is_none()
                || paint.opacity < 1.0 || paint.clips || paint.border > 0. || paint.depth != 0.
                || effects || !still || dynamic,
            _ => !kind.transparent(),
        }
    }

    pub(crate) fn owns_layer(&self, e: u32) -> bool {
        Self::layered(self.layout.tree.n(e).kind, &self.paints[e as usize], self.effects.get(&e).is_some(),
            !self.poses.contains_key(&e), self.dynamic_layer(e))
    }

    pub(crate) fn dynamic_layer(&self, element: u32) -> bool {
        self.bound.get(element as usize).is_some_and(|b| b.dynamic_layer)
    }

    pub(super) fn reserve_instances(&mut self, additional: usize) {
        self.dirty.elements.reserve(additional);
        let tree = &mut self.layout.tree;
        let new = additional.saturating_sub(tree.free_count());
        if new == 0 {
            return;
        }
        let len = tree.nodes.len();
        let needed = len + new;
        let mut capacity = needed.next_power_of_two();
        if len > 0 && capacity >= 4096 && needed <= capacity - capacity / 4 {
            capacity -= capacity / 4;
        }
        let room = capacity - len;
        tree.nodes.reserve_exact(room);
        let slots = if len == 0 { new } else { room };
        self.bound.reserve_exact(slots);
        self.paints.reserve_exact(slots);
    }

    pub(super) fn mark_dirty_instances(&mut self, indices: &[u32]) {
        self.dirty.some.extend_from_slice(indices);
    }

    pub(super) fn create_at(&mut self, instance: &Instance, index: u32) -> u32 {
        let kind = Kind::from_code(instance.kind).unwrap_or(Kind::Group);
        let e = self.layout.tree.create_default(kind);
        let bound = Bound {
            identity: instance.identity,
            node: instance.node.0,
            instance: index,
            content: 0,
            font: 0,
            side: 0,
            described: 0,
            new_for_drawing: self.entrances.observes(),
            dynamic_layer: false,
        };
        if e as usize == self.bound.len() {
            self.bound.push(bound);
            self.paints.push(Paint::default());
        } else {
            self.bound[e as usize] = bound;
        }
        if self.by_identity_synced {
            self.by_identity.insert(instance.identity, e);
        }
        if matches!(kind, Kind::Scroll | Kind::HScroll) {
            self.scrolls.push(e);
        }
        self.dirty.elements.push(e);
        e
    }

    pub(super) fn adopt_children(&mut self, e: u32) {
        if self.layout.tree.children(e) != self.children.as_slice() {
            self.part_children(e);
            self.layout.tree.set_children(e, &self.children);
            self.layout.tree.mark(e, true, ParentChange::None);
        }
    }

    pub(crate) fn mark_mask_shown(&mut self, e: u32) {
        self.bound[e as usize].side |= side::MASK_SHOWN;
    }

    pub(crate) fn fresh_text_mask(&self, e: u32) -> bool {
        let tree = &self.layout.tree;
        let parent = tree.n(e).parent;
        self.bound[e as usize].side & side::MASK_SHOWN == 0 && parent != NIL
            && matches!(tree.children(parent), [label, mask] if *mask == e && tree.n(*label).kind == Kind::Text)
    }

    pub(super) fn part_children(&mut self, e: u32) {
        if self.removed.is_empty() || !self.partings.is_watched() || !self.has_exit_styles() {
            return;
        }
        if self.layout.tree.children(e).iter().any(|&child| self.bound[child as usize].instance == u32::MAX) {
            self.keep_former_children(e);
        }
    }

    pub(crate) fn forget_code(&mut self, id: InstanceId) {
        self.codes.retain(|code| code.identity != id);
        self.drafts.retain(|draft| !matches!(draft.field, DraftField::Private(field, _) if field == id));
        self.redraw();
    }

    fn release(&mut self) {
        if self.removed.is_empty() {
            return;
        }
        self.drafts.retain(|draft| {
            if let DraftField::Private(id, _) = draft.field
                && self.removed.iter().any(|&e| self.bound[e as usize].identity == id)
            {
                return false;
            }
            true
        });
        self.private_fields.retain(|&id| !self.removed.iter().any(|&e| self.bound[e as usize].identity == id));
        self.codes.retain(|code| !self.removed.iter().any(|&e| self.bound[e as usize].identity == code.identity));
        let has_effects = !self.effects.is_empty();
        let has_row_flights = !self.row_flights.is_empty();
        let has_segment_widths = !self.segment_widths.is_empty();
        if self.partings.is_watched() && self.has_exit_styles() {
            for at in 0..self.removed.len() {
                self.note_way_out(self.removed[at]);
            }
        }
        for &e in &self.removed {
            let side = self.bound[e as usize].side;
            if side != 0 {
                if side & side::KEYS != 0 {
                    self.keys.remove(&e);
                }
                if side & side::POSE != 0 {
                    self.poses.remove(&e);
                }
                if side & side::MATCHING != 0 {
                    self.matching.forget(e);
                }
                if side & side::COUNTER != 0 {
                    self.counters.forget(e);
                }
                if side & side::STEP_SCALE != 0 {
                    self.step_scales.forget(e);
                }
                if side & side::CHART != 0 {
                    self.charts.forget(e);
                }
                if side & side::IMAGE_FADE != 0 {
                    self.image_fades.forget(e);
                }
                if side & side::TEXT_MORPH != 0 {
                    self.text_morphs.forget(e);
                }
                if side & side::WATCHED != 0 {
                    self.watched.remove(&e);
                }
                if side & side::ENTRANCE != 0 {
                    self.entrances.forget(e);
                }
                if side & side::LEGEND != 0 {
                    self.layout.legends.remove(&e);
                }
            }
            if has_effects && side & side::EFFECTS != 0 {
                self.letter_text.remove(&e);
                self.effects.remove(&e);
                self.text_paths.update(e, None);
            }
            self.text_rolls.forget(e);
            self.uncovered_texts.forget(e);
            self.found_marks.forget(e);
            if has_segment_widths {
                self.segment_widths.remove(&e);
            }
            self.movers.forget(e);
            self.tilts.forget(e);
            self.answers.forget(e);
            self.signs.forget(e);
            self.concealed.forget(e);
            self.cubes.forget(e);
            if has_row_flights {
                self.row_flights.retain(|row| row.element() != e);
            }
        }
        if !self.scrolls.is_empty() {
            let bound = &self.bound;
            self.scrolls.retain(|&e| bound[e as usize].instance != u32::MAX);
        }
        self.layout.tree.remove_batch(&self.removed);
        self.layout.tree.recycle();
        self.removed.clear();
    }

    fn adopt(&mut self, instances: &[Instance], kept: &[Kept]) {
        self.removed.clear();
        if self.elements.is_empty() {
            self.elements.reserve(instances.len());
            self.reserve_instances(instances.len());
            for (index, instance) in instances.iter().enumerate() {
                let e = self.create_at(instance, index as u32);
                self.elements.push(e);
            }
            return;
        }
        self.ensure_by_identity();
        if self.relearned && self.matches(instances, false) {
            return;
        }
        let fresh = u32::MAX;
        for &e in &self.elements {
            self.bound[e as usize].instance = fresh;
        }
        let old = std::mem::take(&mut self.elements);
        self.elements.reserve(instances.len());
        let mut kept = kept.iter().peekable();
        while let Some(instance) = instances.get(self.elements.len()) {
            let index = self.elements.len();
            if let Some(rows) = kept.next_if(|rows| rows.start == index) {
                for (at, &e) in old[rows.from..rows.from + rows.count].iter().enumerate() {
                    debug_assert_eq!(self.bound[e as usize].identity, instances[index + at].identity);
                    self.bound[e as usize].instance = (index + at) as u32;
                    self.elements.push(e);
                }
                continue;
            }
            let e = match self.by_identity.get(&instance.identity) {
                Some(&e) => {
                    self.bound[e as usize].instance = index as u32;
                    e
                }
                None => self.create_at(instance, index as u32),
            };
            self.elements.push(e);
        }
        for e in old {
            if self.bound[e as usize].instance == fresh {
                self.by_identity.remove(&self.bound[e as usize].identity);
                self.removed.push(e);
            }
        }
    }

    pub fn described(&self, e: u32) -> Option<(u64, u32)> {
        self.bound.get(e as usize).map(|bound| (bound.identity.0, bound.described))
    }

    fn follow_private_draft(&mut self, session: &Session<'_>, id: InstanceId, props: &[EvaluatedProperty], is_new: bool) {
        let name = DraftField::secret_name(session.values(), props);
        let was_private = self.private_fields.contains(&id);
        if name.is_some() && !was_private {
            self.private_fields.push(id);
        } else if name.is_none() && was_private {
            self.private_fields.retain(|&field| field != id);
        }
        if self.drafts.is_empty() {
            return;
        }
        let open = (name.is_some() && !was_private && !is_new).then(|| DraftField::open_key(session.values(), id, props));
        self.drafts.retain_mut(|draft| {
            match &draft.field {
                DraftField::Private(owner, old) if *owner == id && Some(old.as_str()) != name.as_deref() => {
                    self.codes.retain(|code| code.identity != id);
                    return false;
                }
                field if *field == DraftField::Nameless(id) || open.as_ref().is_some_and(|open| field.matches(open)) => {
                    if let Some(name) = name.as_deref() {
                        draft.field = DraftField::Private(id, name.to_owned());
                    }
                }
                _ => {}
            }
            true
        });
    }

    pub(super) fn refresh(&mut self, session: &Session<'_>, index: usize) -> Result<()> {
        let e = self.elements[index];
        let instance = &session.instances()[index];
        let is_new = std::mem::replace(&mut self.bound[e as usize].described, session.revision() as u32) == 0;
        let props = instance
            .properties
            .slice(session.properties())
            .ok_or(Error::InvalidReference)?;
        let kind = self.layout.tree.n(e).kind;
        if kind.is_input() {
            self.follow_private_draft(session, instance.identity, props, is_new);
        }
        if kind == Kind::SearchField && !self.drafts.is_empty() && let Some(binding) = bound_search_query(session, props) {
            let field = DraftField::of(session.values(), instance.identity, props);
            for draft in self.drafts.iter_mut().filter(|draft| draft.field == field) {
                if draft.search_binding.as_deref().is_some_and(|expected| expected != binding) {
                    draft.search_binding_stale = true;
                }
            }
        }
        if let Some(fast) = self.templates.describe_fast(
            session,
            &mut self.theme,
            &mut self.const_inks,
            &mut self.layout.tree,
            instance.node,
            kind,
            props,
            &self.limits,
        )? {
            return self.apply_described(session, instance, e, kind, props, fast, false);
        }
        self.refresh_slow(index, session, instance, e, kind, props)
    }

    #[cold]
    fn refresh_slow(
        &mut self,
        index: usize,
        session: &Session<'_>,
        instance: &Instance,
        e: u32,
        kind: Kind,
        props: &[EvaluatedProperty],
    ) -> Result<()> {
        let next = describe(index, session, &mut self.theme, &mut self.const_inks, kind, props, &self.limits)?;
        let document = session.document();
        let dynamic_layer = document.tree.node(instance.node)
            .and_then(|node| node.properties.slice(&document.tree.properties))
            .is_some_and(|properties| properties.iter().any(|p| {
                p.key == 199 || (matches!(p.key, 17 | 21..=23 | 44..=47 | 174)
                    && matches!(p.value, crate::model::PropertyValue::Expression(_)))
            }));
        let still = next.pose.is_still();
        if let Some(legend) = next.legend {
            self.layout.legends.insert(e, legend);
            self.bound[e as usize].side |= side::LEGEND;
        } else if kind == Kind::Chart && self.bound[e as usize].side & side::LEGEND != 0 {
            self.layout.legends.remove(&e);
            self.bound[e as usize].side &= !side::LEGEND;
        }
        let tree = &mut self.layout.tree;
        let old_id = tree.style_id(e);
        let style_id = if !next.style_touched && tree.is_default_style(e) {
            old_id
        } else if next.style_touched {
            tree.intern_derived_style(next.style.derived())
        } else {
            tree.intern_default_style()
        };
        let owned_style = style_id != old_id || next.style_touched || !tree.is_default_style(e);
        let fast = super::templates::FastDescribed {
            transition: next.transition,
            matched_id: next.matched_id,
            effects: next.effects.map(std::sync::Arc::new),
            style_id,
            content: next.content,
            font: next.font,
            value: next.value,
            insets: next.insets,
            paint: next.paint,
            pose: next.pose,
            pose_still: still,
            has_text_morph: kind == Kind::Text,
            has_watched_key: true,
            has_image_fade: kind == Kind::Image,
            has_hidden_words: kind == Kind::Text,
            dynamic_layer,
            name: next.name,
            target: next.target,
        };
        self.apply_described(session, instance, e, kind, props, fast, owned_style)
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn apply_described(
        &mut self,
        session: &Session<'_>,
        instance: &Instance,
        e: u32,
        kind: Kind,
        props: &[EvaluatedProperty],
        mut next: super::templates::FastDescribed,
        owned_style: bool,
    ) -> Result<()> {
        if self.is_pointed {
            self.wear_state(session, instance, e, kind, props, &mut next.paint)?;
        }
        if session.is_protected(instance.identity) && next.effects.as_ref().is_none_or(|fx| !fx.guarded || fx.only_secret) {
            let mut fx = next.effects.as_deref().cloned().unwrap_or_default();
            (fx.guarded, fx.only_secret) = (true, false);
            next.effects = Some(std::sync::Arc::new(fx));
        }
        self.bound[e as usize].dynamic_layer = next.dynamic_layer;
        let mut side = self.bound[e as usize].side;
        let transition = next.transition.map(|id| session.values().string(id)).transpose()?.unwrap_or("");
        if let Some(matched_id) = next.matched_id {
            let id = session.values().string(matched_id)?;
            if !id.is_empty() {
                self.matching.name(e, id);
                side |= side::MATCHING;
            } else if side & side::MATCHING != 0 {
                self.matching.name(e, "");
                side &= !side::MATCHING;
            }
        } else if side & side::MATCHING != 0 {
            self.matching.name(e, "");
            side &= !side::MATCHING;
        }
        if !transition.is_empty() {
            self.entrances.style(e, transition);
            side |= side::ENTRANCE;
        } else if side & side::ENTRANCE != 0 {
            self.entrances.style(e, "");
        }
        if self.entrances.names_views() {
            self.entrances.name(e, last(props, &[ID]).map(|id| session.values().text(id)).transpose()?.as_deref().unwrap_or(""));
            side |= side::ENTRANCE;
        }
        if kind == Kind::Text {
            let words = if next.has_hidden_words {
                hidden_words(session, self.instance_of(e), props, &self.host_text_layouts)?
            } else {
                0
            };
            side = (side & !side::WORDS) | words;
        }
        if kind == Kind::PieChart && !self.native_loops {
            self.counters.update(e, next.effects.as_ref().and_then(|fx| fx.pie()).map_or("", |pie| &pie.text));
            side |= side::COUNTER;
        }
        if matches!(kind, Kind::Chart | Kind::ChartPreview | Kind::ChartLegend) {
            self.charts.update(e, kind, session.values(), props);
            side |= side::CHART;
        }
        if kind == Kind::Chart {
            self.step_scales.update(e, session.values(), props, &self.charts);
            side |= side::STEP_SCALE;
        }
        if kind == Kind::Image {
            if next.has_image_fade {
                let fade = last(props, &[127]);
                if fade.is_some() {
                    let tint = next.paint.tint.shown().map(|ink| self.theme.rgba(ink));
                    let name = last(props, &[self.state_image(e).unwrap_or(IMAGE)]);
                    self.image_fades.update(e, session.values(), fade, name, tint)?;
                    side |= side::IMAGE_FADE;
                } else if side & side::IMAGE_FADE != 0 {
                    self.image_fades.forget(e);
                    side &= !side::IMAGE_FADE;
                }
            } else if side & side::IMAGE_FADE != 0 {
                self.image_fades.forget(e);
                side &= !side::IMAGE_FADE;
            }
        }
        let mut noted = None;
        let had_effects = side & side::EFFECTS != 0;
        if kind == Kind::Text {
            if next.effects.is_some() || had_effects {
                self.text_paths.update(e, next.effects.as_ref().and_then(|fx| fx.text_path()));
                let roll = next.effects.as_ref().and_then(|fx| fx.text_roll());
                let text = if roll.is_none() {
                    None
                } else if let Some(Value::String(id)) = last(props, &[TEXT, BINDING, SPANS]) {
                    Some(fingerprint_str(session.values().string(id)?))
                } else {
                    Some(fingerprint_str(&content(session.values(), kind, props)?.0))
                };
                self.text_rolls.update(e, roll, text);
            }
            if self.uncovered_texts.holds(e) {
                let hides = side & side::HIDDEN_WORDS != 0;
                let hidden = hides.then(|| hidden(session, self.instance_of(e), props)).transpose()?;
                if self.uncovered_texts.follow(e, hidden.as_ref()) {
                    self.repaint(e);
                }
            }
            let counts = self.layout.tree.style_by_id(next.style_id).has(flag::COUNTER);
            let change = if next.has_text_morph {
                match last(props, &[149]) {
                    Some(Value::String(key)) => Some(session.values().string(key)?),
                    other => other.map(|_| ""),
                }
            } else {
                None
            };
            if let Some(change) = change.filter(|&change| !counts && (change == "textMorph" || !self.native_loops)) {
                let text = || content(session.values(), kind, props);
                let color = self.theme.color(next.paint.foreground, "text");
                match change {
                    "stream" => self.text_morphs.stream(e, text()?.0, color),
                    "textMorph" => {
                        let curve = next.effects.as_ref().and_then(|fx| fx.motions.as_ref()).and_then(|m| m.moves());
                        self.text_morphs.update(e, text()?.0, curve, color);
                    }
                    _ => noted = Some(color),
                }
                side |= side::TEXT_MORPH;
            } else if side & side::TEXT_MORPH != 0 {
                self.text_morphs.forget(e);
                side &= !side::TEXT_MORPH;
            }
            if counts {
                self.counters.update(e, &content(session.values(), kind, props)?.0);
                side |= side::COUNTER;
            } else if side & side::COUNTER != 0 {
                self.counters.forget(e);
                side &= !side::COUNTER;
            }
        }
        if next.has_watched_key {
            let watched = watched(kind, props, session.values(), next.effects.as_deref())?.or_else(|| {
                let shown = self.watched.get(&e).filter(|_| side & side::TEXT_MORPH != 0 && !self.native_loops);
                shown.filter(|shown| matches!(shown, crate::display::Watched::Text { text, .. } if self.text_morphs.shows(e, text))).cloned()
            });
            if let (Some(color), Some(crate::display::Watched::Text { style, text })) = (noted, &watched) {
                self.text_morphs.note(e, text, color, !style.is_empty());
            }
            if watched.is_some() {
                side |= side::WATCHED;
            } else {
                side &= !side::WATCHED;
            }
            self.watch(e, watched);
        } else if side & side::WATCHED != 0 {
            self.watch(e, None);
            side &= !side::WATCHED;
        }
        if std::mem::take(&mut self.bound[e as usize].new_for_drawing) {
            if let (Some(index), Some(parent)) = (instance.row_index, instance.parent)
                && let Some(list) = session.instances().get(parent as usize)
                && session.lazy_rows(list.identity).is_some()
            {
                self.entrances.row(e, list.identity, index as usize);
                side |= side::ENTRANCE;
            }
            let implicit = Self::layered(kind, &next.paint, next.effects.is_some(), next.pose_still, next.dynamic_layer);
            let animated = implicit && (self.movers.updates.records || self.structural_animation > 0.0 || self.entrances.update_duration > 0.);
            if animated || !transition.is_empty() {
                self.entrances.inserted(e, transition, animated);
                side |= side::ENTRANCE;
            }
        }
        if self.movers.updates.records
            && (next.effects.is_some()
                || !next.pose_still
                || side & (side::POSE | side::MATCHING | side::EFFECTS) != 0
                || next.paint.insets
                || self.paints[e as usize] != next.paint
                || self.layout.tree.style_id(e) != next.style_id
                || self.movers.motions.contains_key(&e))
        {
            let owns = next.effects.as_ref().is_some_and(|effects| effects.motions.is_some());
            self.record(e, owns);
        }
        let tree = &self.layout.tree;
        let paint = &self.paints[e as usize];
        let was_reached = tree.n(e).has(bit::REACHED);
        let repaints = !self.reaches.is_empty() && *paint != next.paint;
        let refresh_host = kind == Kind::Text && side & side::REFRESHED != 0
            && paint.foreground != next.paint.foreground && session.trust() == crate::model::Trust::App
            && matches!(super::host_text::host_text_ref(props, session.values()), Some((_, 0)));
        let clips = paint.clips != next.paint.clips;
        let lifts = paint.depth != next.paint.depth;
        self.raised += usize::from(next.paint.depth != 0.0);
        self.raised -= usize::from(paint.depth != 0.0);
        self.paints.set(e as usize, next.paint);
        let mut next_pose = next.pose;
        let mut pose_still = next.pose_still;
        if side & side::REFRESHED != 0 {
            let prior = if side & side::POSE != 0 {
                self.poses.get(&e).copied().unwrap_or_default()
            } else {
                Pose::default()
            };
            if next_pose.keep_equal_signs(prior) {
                pose_still = next_pose.is_still();
            }
        } else {
            side |= side::REFRESHED;
        }
        let old = if pose_still {
            if side & side::POSE != 0 {
                side &= !side::POSE;
                self.poses.remove(&e)
            } else {
                None
            }
        } else {
            side |= side::POSE;
            self.poses.insert(e, next_pose)
        };
        if next.effects.is_some() {
            side |= side::EFFECTS;
        } else {
            side &= !side::EFFECTS;
        }
        let turned = std::mem::replace(&mut self.bound[e as usize].side, side) ^ side;
        let mut spreads = turned & side::WORDS != 0 || old != (!pose_still).then_some(next_pose);
        if had_effects { self.forget_removed_cube(e, next.effects.as_deref()); }
        spreads |= match next.effects {
            Some(effects)
                if !had_effects
                    || self
                        .effects
                        .get(&e)
                        .is_none_or(|old| !std::sync::Arc::ptr_eq(old, &effects) && **old != *effects) =>
            {
                self.follow_clock(e, effects.time_offset);
                self.movers.is_timed |= effects.timing().is_some();
                if effects.has_letter_body() {
                    self.letter_text.insert(e, LetterLayout::default());
                } else if !self.letter_text.is_empty() {
                    self.letter_text.remove(&e);
                }
                self.effects.insert(e, effects);
                true
            }
            Some(_) => false,
            None if !had_effects => false,
            None => {
                if let Some(old) = self.effects.remove(&e) {
                    if old.time_offset != 0.0 {
                        self.effects.insert(e, old);
                        self.follow_clock(e, 0.0);
                        self.effects.remove(&e);
                    }
                    if !self.letter_text.is_empty() {
                        self.letter_text.remove(&e);
                    }
                    true
                } else {
                    false
                }
            }
        };
        let tree = &mut self.layout.tree;
        tree.m(e).name = next.name;
        let old_id = tree.style_id(e);
        let (restyled, new_id) = if next.style_id == old_id {
            if owned_style {
                tree.release_style_id(next.style_id);
            }
            (false, old_id)
        } else if owned_style {
            (true, next.style_id)
        } else {
            (true, tree.retain_style_id(next.style_id))
        };
        let mut hides = false;
        let rewritten = self.bound[e as usize].content != next.content;
        let font = std::mem::replace(&mut self.bound[e as usize].font, next.font);
        let font_changed = font != next.font;
        if font_changed && tree.n(e).kids.count != 0 {
            tree.invalidate_subtree(e);
        }
        let mut layout = restyled || rewritten || font_changed || refresh_host;
        let mut change = ParentChange::None;
        if restyled {
            if tree.n(e).parent == NIL
                && !was_reached
                && !self.movers.updates.records
                && !matches!(kind, Kind::HList | Kind::List)
            {
                tree.replace_style_id(e, new_id);
            } else {
                let vertical = tree.host_kind(e) == Some(Kind::VStack);
                let (old, new) = (tree.style_by_id(old_id), tree.style_by_id(new_id));
                let was_hidden = old.has(flag::HIDDEN);
                hides = was_hidden != new.has(flag::HIDDEN);
                if hides && (self.movers.updates.records || self.structural_animation > 0.) {
                    self.movers.updates.hidden.push((e, was_hidden));
                }
                change = old.parent_change(new, vertical);
                let spaced = old.spacing.to_bits() != new.spacing.to_bits();
                tree.replace_style_id(e, new_id);
                if spaced && (kind == Kind::HList || kind == Kind::List && !tree.style(e).has(flag::GRID)) {
                    for &list in &self.lists {
                        if tree.host(list) == Some(e) {
                            tree.rows_mut(list).request_reflow(0, NONE_ROW, false);
                        }
                    }
                }
            }
        }
        if hides || spreads || clips {
            tree.forget_reach(e);
        }
        if lifts && tree.n(e).parent != NIL {
            let parent = tree.n(e).parent;
            tree.forget_reach(parent);
        }
        if kind == Kind::HScroll || kind == Kind::Scroll {
            let pager = tree.is_pager(e);
            let scroll = tree.own_scroll(e);
            layout |= pager && scroll.value != next.value;
            scroll.value = next.value;
            scroll.target = next.target;
            let insets = self.host_insets.filter(|_| next.insets == [0.; 2] && self.inset_scrolls.contains(&e)).unwrap_or(next.insets);
            layout |= [scroll.inset_top, scroll.inset_bottom] != insets;
            [scroll.inset_top, scroll.inset_bottom] = insets;
        }
        self.bound[e as usize].content = next.content;
        if layout {
            let node = tree.n(e);
            if node.parent != NIL || !node.has(bit::NEEDS) || node.has(bit::MEASURED) {
                if change == ParentChange::Visibility {
                    tree.forget_laid(e);
                }
                tree.mark(e, true, change);
            }
        }
        if repaints || restyled && !self.reaches.is_empty() {
            self.repaint(e);
        }
        Ok(())
    }

    pub(super) fn fill_rows(&mut self, session: &Session<'_>, index: usize, count: usize) -> Result<()> {
        let e = self.elements[index];
        let tree = &mut self.layout.tree;
        let mut learned = self.facts.get_mut(&session.instances()[index].identity);
        let before = if tree.is_lazy(e) { tree.rows(e).count() } else { 0 };
        let previous = learned.as_mut().and_then(|l| l.take_previous_heights(before, count));
        let learned = learned.as_deref();
        let facts = learned.map(|learned| &learned.facts);
        let version = learned.map_or(0, |learned| learned.version);
        let hint = |at: usize| {
            facts.and_then(|f| f.heights.get(at).copied()).map_or(0.0, super::rows::from_hint)
        };
        let keys = facts.map_or(&[][..], |f| &f.keys);
        self.bound[e as usize].side |= side::KEYS;
        let (laid, known) = self.keys.entry(e).or_default();
        let fresh = !tree.is_lazy(e);
        let changed = fresh || tree.rows(e).count() != count || *laid != version;
        if fresh {
            if *laid != version { tree.forget_laid(e); }
            let rows = tree.make_lazy(e);
            if count >= 256 && let Some(buffers) = self.row_buffers.take() {
                rows.elements = buffers.elements;
                rows.heights = buffers.heights;
                rows.offsets = buffers.offsets;
                *known = buffers.keys;
            }
            rows.elements.resize(count, NIL);
            rows.heights.extend((0..count).map(hint));
            tree.mark(e, true, ParentChange::None);
        } else if changed {
            tree.forget_laid(e);
            tree.mark(e, true, ParentChange::None);
            if tree.host(e).is_some_and(|list| tree.style(list).has(flag::GRID)) {
                self.layout.capture_grid_anchor(e, true);
            }
            let tree = &mut self.layout.tree;
            let edit = learned.and_then(|learned| learned.edit);
            let in_place = learned.is_some_and(|learned| learned.in_place);
            let rows = tree.rows_mut(e);
            rows.follow_with_hints(known, keys, count, edit, in_place, hint, previous.as_ref());
        } else {
            tree.rows_mut(e).elements.fill(NIL);
        }
        let tree = &mut self.layout.tree;
        if changed {
            known.clear();
            if keys.len() > known.capacity() {
                known.reserve_exact(keys.len() + (keys.len() / 8).max(64));
            }
            known.extend_from_slice(keys);
        }
        *laid = version;
        if let Some((_, hints)) = self.host_heights.iter().find(|(node, _)| *node == session.instances()[index].node.0)
            && hints.len() == count
        {
            let rows = tree.rows_mut(e);
            for (at, &height) in hints.iter().enumerate() {
                let previous = rows.heights[at];
                if (height != 0. && previous != height) || (!is_measured(previous) && is_measured(height)) {
                    rows.heights[at] = height;
                    rows.request_reflow(at, at, false);
                }
            }
        }
        let headers = facts.map_or(&[][..], |f| &f.sections);
        if tree.rows(e).headers != headers {
            let rows = tree.rows_mut(e);
            rows.headers = headers.to_vec();
            rows.request_reflow(0, usize::MAX, true);
            for at in 0..tree.children(e).len() {
                let row = tree.children(e)[at];
                tree.invalidate(row);
            }
            tree.mark(e, true, ParentChange::None);
        }
        for at in 0..tree.children(e).len() {
            let row = tree.children(e)[at];
            let instance = &session.instances()[self.bound[row as usize].instance as usize];
            if let Some(at) = instance.row_index {
                tree.realized(e, at as usize, row);
            }
        }
        Ok(())
    }

    pub(super) fn fill_rows_incremental(
        &mut self,
        session: &Session<'_>,
        index: usize,
        count: usize,
        rows_aligned: bool,
        removed: &[u32],
        fresh: &[u32],
    ) -> Result<()> {
        let e = self.elements[index];
        let instances = session.instances();
        let learned = self.facts.get(&instances[index].identity);
        let version = learned.map_or(0, |learned| learned.version);
        let headers = learned.map_or(&[][..], |learned| &learned.facts.sections);
        let tree = &mut self.layout.tree;
        let can_reuse = rows_aligned
            && tree.is_lazy(e)
            && tree.rows(e).count() == count
            && self.keys.get(&e).is_some_and(|(laid, _)| *laid == version)
            && tree.rows(e).headers == headers;
        if !can_reuse {
            return self.fill_rows(session, index, count);
        }
        for &row in removed {
            let slot = tree.n(row).row as usize;
            if let Some(cell) = tree.rows_mut(e).elements.get_mut(slot)
                && *cell == row
            {
                *cell = NIL;
            }
        }
        for &row in fresh {
            if let Some(at) = instances[self.bound[row as usize].instance as usize].row_index {
                tree.realized(e, at as usize, row);
            }
        }
        Ok(())
    }

    pub fn scroll_by(&mut self, e: u32, distance: f64) -> bool {
        let moved = self.scroll_offset(e, distance, false);
        if moved && self.layout.tree.is_pager(e) {
            self.layout.tree.invalidate(e);
            self.laid = None;
        }
        moved
    }

    pub fn follow_scroll(&mut self, e: u32, distance: f64) -> bool {
        self.scroll_offset(e, distance, true)
    }

    fn scroll_offset(&mut self, e: u32, distance: f64, follow_pager: bool) -> bool {
        let tree = &mut self.layout.tree;
        let node = tree.n(e);
        let (kind, width) = (node.kind, node.frame.width);
        if !distance.is_finite() || !matches!(kind, Kind::Scroll | Kind::HScroll | Kind::TokenField) {
            return false;
        }
        let offset = tree.offset(e);
        if kind == Kind::HScroll {
            let furthest = (tree.content(e).width - width).max(0.0);
            let x = (offset.x + distance).max(0.0).min(furthest);
            tree.own_scroll(e).offset.x = x;
            if follow_pager && tree.is_pager(e) && tree.follow_pager(e, offset.x) {
                tree.invalidate(e);
                self.laid = None;
            }
            return x != offset.x;
        }
        let furthest = tree.max_offset(e);
        let y = (offset.y + distance).max(0.0).min(furthest);
        let bottom = tree.anchors_bottom(e);
        let scroll = tree.own_scroll(e);
        scroll.offset.y = y;
        if bottom {
            scroll.sticks_to_bottom = y >= furthest - 0.5;
        }
        y != offset.y
    }

    fn collect_dirty_texts(&mut self, session: &Session<'_>) {
        let mut prep = std::mem::take(&mut self.scratch.prep);
        let mut stack = std::mem::take(&mut self.scratch.prep_stack);
        prep.clear();
        let tree = &self.layout.tree;
        let has_bounds = !tree.boundaries.is_empty();
        let instances = session.instances();
        let properties = session.properties();
        let values = session.values();
        let bound = &self.bound;
        let host_texts = &self.host_texts;
        let host_text_layouts = &self.host_text_layouts;
        let mut walk = |start: u32, bound_set: Option<&crate::hashing::Set<u32>>, skip_bounds: bool| {
            stack.clear();
            stack.push(start);
            while let Some(e) = stack.pop() {
                if e == NIL || !tree.is_live(e) {
                    continue;
                }
                let node = tree.n(e);
                if node.has(bit::HELD) {
                    continue;
                }
                let style = tree.style(e);
                if style.has(flag::HIDDEN) {
                    continue;
                }
                if node.kind == Kind::Text {
                    if (node.has(bit::NEEDS | bit::TEXT_STALE) || !node.has(bit::MEASURED))
                        && !style.has(flag::COUNTER)
                    {
                        let instance = bound[e as usize].instance;
                        let props = instances
                            .get(instance as usize)
                            .and_then(|i| i.properties.slice(properties));
                        if !host_texts.is_empty()
                            && let Some(props) = props
                            && let Some((name, generation)) = super::host_text::host_text_ref(props, values)
                            && host_texts.contains(name)
                            && matches!(
                                host_text_layouts.get(name, generation),
                                Some(super::host_text::HostTextEntry::Ready(_))
                            )
                        {
                            continue;
                        }
                        let line_limit = props
                            .and_then(|props| last(props, &[LINE_LIMIT]))
                            .and_then(|v| values.integer(v))
                            .unwrap_or(0);
                        let inner_w = node.frame.width - style.padding.horizontal();
                        let width = if node.frame.width > 0.0
                            && inner_w > 0.0
                            && node.text_width.is_finite()
                            && node.text_width > 0.0
                        {
                            inner_w.floor().max(0.0)
                        } else {
                            f64::INFINITY
                        };
                        prep.push(TextPrep {
                            instance,
                            line_limit,
                            width,
                            exact: false,
                        });
                    }
                    continue;
                }
                if !node.has(bit::PENDING) && e != start {
                    continue;
                }
                if node.kind == Kind::Fits {
                    let chosen = tree.chosen(e);
                    if chosen != NIL {
                        stack.push(chosen);
                        continue;
                    }
                }
                for &c in tree.children(e).iter().rev() {
                    if skip_bounds
                        && match bound_set {
                            Some(set) => set.contains(&c),
                            None => tree.boundaries.iter().any(|b| b.element == c),
                        }
                    {
                        continue;
                    }
                    stack.push(c);
                }
            }
        };
        for boundary in &tree.boundaries {
            walk(boundary.element, None, false);
        }
        if self.root != NIL && tree.n(self.root).has(bit::PENDING) {
            let bound_set = (tree.boundaries.len() >= 16)
                .then(|| tree.boundaries.iter().map(|b| b.element).collect());
            walk(self.root, bound_set.as_ref(), has_bounds);
        }
        self.scratch.prep = prep;
        self.scratch.prep_stack = stack;
    }

    pub fn layout<H: TextHost>(
        &mut self,
        session: &Session<'_>,
        host: &mut H,
        viewport: Size,
    ) -> Result<()> {
        self.laid = None;
        self.sync(session)?;
        if self.root == NIL {
            return Err(Error::InvalidReference);
        }
        let pager = self.apply_host_insets(session);
        if self.layout.legends.values().any(|legend| legend.above == super::legend::CARD_HEIGHT && legend.letters.len() > 1) {
            self.chart_widths = crate::display::chart_loading::measure(host);
        }
        if !self.frames_only && host.wants_prepare_texts() {
            self.collect_dirty_texts(session);
            let count = self.scratch.prep.len();
            let can_probe = count >= 8
                && self.layout.tree.boundaries.is_empty()
                && self.lists.iter().all(|&l| self.layout.tree.rows(l).estimate > 0.0);
            if can_probe {
                let saved_resized = self.layout.rows_resized;
                let mut saved_heights = std::mem::take(&mut self.scratch.saved_heights);
                saved_heights.clear();
                let mut all_unmeasured = true;
                for &l in &self.lists {
                    let kids = self.layout.tree.n(l).kids;
                    for k in 0..kids.len() {
                        let row = self.layout.tree.id(kids, k);
                        if self.layout.tree.n(row).has(bit::BELOW) {
                            let idx = self.layout.tree.n(row).row as usize;
                            if let Some(&h) = self.layout.tree.rows(l).heights.get(idx) {
                                if super::rows::is_measured(h) {
                                    all_unmeasured = false;
                                }
                                saved_heights.push((l, idx, h));
                            }
                        }
                    }
                }
                host.set_deferring_texts(true);
                {
                    let mut probe = PageMeasurer {
                        native: self.native_loops,
                        frames_only: self.frames_only,
                        compact: self.theme.compact,
                        segment_widths: Some(&mut self.segment_widths),
                        session,
                        bound: &self.bound,
                        host_texts: &self.host_texts,
                        host_text_layouts: &self.host_text_layouts,
                        fields: self.fields,
                        host,
                        failure: None,
                    };
                    self.layout.probe_size(&mut probe, self.root, viewport);
                }
                host.set_deferring_texts(false);
                let deferred = host.take_deferred_texts();
                if !deferred.is_empty() {
                    let mut batch = std::mem::take(&mut self.scratch.prep);
                    batch.clear();
                    for &(instance, line_limit, width) in &deferred {
                        batch.push(TextPrep { instance, line_limit, width, exact: true });
                    }
                    host.prepare_texts(&batch, session);
                    self.scratch.prep = batch;
                    for &(instance, _, _) in &deferred {
                        if let Some(&e) = self.elements.get(instance as usize) {
                            self.layout.tree.invalidate(e);
                        }
                    }
                    if all_unmeasured {
                        self.layout.rows_resized = saved_resized;
                    }
                    for &(l, idx, h) in &saved_heights {
                        let row = self.layout.tree.rows(l).elements.get(idx).copied().unwrap_or(NIL);
                        if row != NIL && self.layout.tree.n(row).has(bit::BELOW) {
                            let rows = self.layout.tree.rows_mut(l);
                            if rows.heights.get(idx).is_some_and(|&cur| cur != h) {
                                rows.heights[idx] = h;
                                rows.request_reflow(idx, idx, false);
                            }
                        }
                    }
                }
                saved_heights.clear();
                self.scratch.saved_heights = saved_heights;
            } else if count >= 4 {
                host.prepare_texts(&self.scratch.prep, session);
            }
        }
        let mut place = |page: &mut Self| {
            page.update_pinned_headers(viewport);
            let mut measure = PageMeasurer {
                native: page.native_loops,
                frames_only: page.frames_only,
                compact: page.theme.compact,
                segment_widths: Some(&mut page.segment_widths),
                session,
                bound: &page.bound,
                host_texts: &page.host_texts,
                host_text_layouts: &page.host_text_layouts,
                fields: page.fields,
                host,
                failure: None,
            };
            page.layout.layout(&mut measure, page.root, viewport);
            measure.failure
        };
        let mut failure = place(self);
        if failure.is_none() && pager && self.fit_host_insets(true) {
            failure = place(self);
        }
        match failure {
            Some(error) => Err(error),
            None => {
                if !self.charts.is_empty() {
                    let bound = &self.bound;
                    self.charts.measure(&self.layout, session, |e| bound[e as usize].instance, host);
                }
                self.hosted_fields.clear();
                if self.fields.hosts_text_fields {
                    for (element, node) in self.layout.tree.nodes.iter().enumerate() {
                        if node.kind == Kind::TextField
                            && host.page_hosts_field(self.bound[element].instance, node.frame.width, session)
                        {
                            self.hosted_fields.insert(element as u32);
                        }
                    }
                }
                if self.is_calm() {
                    self.laid = Some(self.layout_key(viewport));
                }
                Ok(())
            }
        }
    }

    fn update_pinned_headers(&mut self, viewport: Size) {
        for i in 0..self.lists.len() {
            let rows = self.lists[i];
            if !self.layout.tree.is_lazy(rows) {
                continue;
            }
            let pinned = if self.holds_headers && self.has_headers(rows) {
                self.window(rows, viewport)
                    .and_then(|seen| self.pinned(rows, &seen))
                    .and_then(|row| self.layout.tree.rows(rows).elements.get(row as usize).copied())
                    .unwrap_or(NIL)
            } else {
                NIL
            };
            if self.layout.tree.rows(rows).pinned != pinned {
                self.layout.tree.rows_mut(rows).pinned = pinned;
            }
        }
    }

    pub fn measure_root<H: TextHost>(
        &mut self,
        session: &Session<'_>,
        host: &mut H,
        proposal: Size,
    ) -> Result<Size> {
        self.host_element(session, host, None, proposal, None, false).map(|v| v.0)
    }

    pub(crate) fn host_element<H: TextHost>(
        &mut self,
        session: &Session<'_>,
        host: &mut H,
        id: Option<InstanceId>,
        proposal: Size,
        origin: Option<Point>,
        stale: bool,
    ) -> Result<(Size, Frame, Size, u8)> {
        self.laid = None;
        self.sync(session)?;
        if self.root == NIL {
            return Err(Error::InvalidReference);
        }
        let element = match id {
            Some(id) => {
                self.ensure_by_identity();
                self.live(id).ok_or(Error::InvalidReference)?
            }
            None => self.root,
        };
        let mut measure = PageMeasurer {
            native: self.native_loops,
            frames_only: self.frames_only,
            compact: self.theme.compact,
            segment_widths: Some(&mut self.segment_widths),
            session,
            bound: &self.bound,
            host_texts: &self.host_texts,
            host_text_layouts: &self.host_text_layouts,
            fields: self.fields,
            host,
            failure: None,
        };
        let answer = if let Some(p) = origin {
            if stale {
                self.layout.tree.invalidate(element);
                self.layout.tree.m(element).text_width = f32::NAN;
            }
            let mut pass = super::engine::Pass::new(&mut self.layout, &mut measure);
            pass.place(element, Frame { x: p.x, y: p.y, width: proposal.width, height: proposal.height });
            proposal
        } else {
            self.layout.root_size(&mut measure, element, proposal)
        };
        let node = self.layout.tree.n(element);
        match measure.failure {
            Some(error) => Err(error),
            None => Ok((answer, node.frame, node.proposal, node.range as u8)),
        }
    }
}

struct PageMeasurer<'a, 'd, H> {
    compact: Option<crate::controls::segments::Compact>,
    segment_widths: Option<&'a mut Map<u32, Vec<f64>>>,
    frames_only: bool,
    native: bool,
    session: &'a Session<'d>,
    bound: &'a [Bound],
    host_texts: &'a std::collections::HashSet<String>,
    host_text_layouts: &'a super::host_text::HostTextCache,
    fields: crate::controls::field_style::FieldHost,
    host: &'a mut H,
    failure: Option<Error>,
}

impl<'a, H: TextHost> PageMeasurer<'a, '_, H> {
    fn ready_host_text(&self, e: u32) -> Option<&'a super::host_text::HostTextLayout> {
        if self.host_texts.is_empty() {
            return None;
        }
        let (_, props) = self.properties(e);
        let (name, generation) = super::host_text::host_text_ref(props, self.session.values())?;
        if !self.host_texts.contains(name) {
            return None;
        }
        match self.host_text_layouts.get(name, generation) {
            Some(super::host_text::HostTextEntry::Ready(layout)) => Some(layout),
            _ => None,
        }
    }

    fn properties(&self, e: u32) -> (u32, &'a [EvaluatedProperty]) {
        let index = self.bound[e as usize].instance;
        let props = self
            .session
            .instances()
            .get(index as usize)
            .and_then(|i| i.properties.slice(self.session.properties()));
        (index, props.unwrap_or_default())
    }

    fn identity(&self, e: u32) -> Option<InstanceId> {
        let index = self.bound[e as usize].instance;
        self.session.instances().get(index as usize).map(|i| i.identity)
    }

    fn answer(&mut self, tree: &Tree, e: u32, max_width: f64) -> Result<TextAnswer> {
        if let Some(layout) = self.ready_host_text(e) {
            return Ok(TextAnswer { size: layout.size, reusable: true });
        }
        let (instance, props) = self.properties(e);
        let line_breaks = self.frames_only.then(|| {
            let style = tree.style(e);
            style.reuses_text_width()
                && (style.accepts_width_range(true) || style.max_width == f64::INFINITY && tree.memo(e).is_some())
        });
        let values = self.session.values();
        let line_limit = last(props, &[LINE_LIMIT]).and_then(|v| values.integer(v));
        if self.host.page_text_uses_session() {
            return Ok(self.host.page_text(
                TextItem {
                    text: "",
                    line_limit: line_limit.unwrap_or(0),
                    instance,
                },
                max_width,
                self.session,
                props,
                Value::Null,
                line_breaks,
            ));
        }
        let kind = Kind::from_code(self.session.instances()[instance as usize].kind);
        let (text, spans) = content(values, kind.unwrap_or(Kind::Group), props)?;
        Ok(self.host.page_text(
            TextItem {
                text: &text,
                line_limit: line_limit.unwrap_or(0),
                instance,
            },
            max_width, self.session, props, spans, line_breaks,
        ))
    }
}

impl<H: TextHost> Measurer for PageMeasurer<'_, '_, H> {
    fn control(&mut self, tree: &Tree, e: u32, max_width: f64) -> Option<Size> {
        if tree.n(e).kind == Kind::TokenField {
            return crate::controls::tokens::measure(self.session, self.properties(e).1, max_width, self.native, self.host);
        }
        if tree.n(e).kind == Kind::TextField {
            let (instance, props) = self.properties(e);
            if let Some(size) = self.host.page_control(instance, max_width, self.session) {
                return Some(size);
            }
            let (bound, _) = content(self.session.values(), Kind::TextField, props).ok()?;
            return crate::controls::field_label::measure_field(
                self.session, instance, props, bound, max_width, tree.style(e).padding, self.fields, self.host,
            );
        }
        let (_, props) = self.properties(e);
        if matches!(tree.n(e).kind, Kind::Chart | Kind::ChartLegend) {
            return crate::controls::charts::size(tree.n(e).kind, self.session.values(), props, max_width, self.host);
        }
        if tree.n(e).kind == Kind::StepSlider {
            let sizes = last(props, &[MARKERS]).and_then(|v| crate::controls::step_slider::markers(self.session.values(), v).ok()?);
            let widths = self.segment_widths.as_mut()?;
            widths.remove(&e);
            if let Some(sizes) = sizes {
                let all = sizes.map(|size| self.host.marker_width(size as f32));
                widths.insert(e, all.into_iter().collect::<Option<_>>()?);
            }
            return None;
        }
        if tree.n(e).kind != Kind::Segments { return None; }
        let titles = crate::display::SegmentTitles::read(self.session.values(), props, self.compact).ok()?;
        if self.segment_widths.is_none() {
            let mut index = 0;
            return titles.measure(tree.style(e), max_width, |label, size| {
                let width = self.host.segment_width(label, size)?;
                let item = titles.item(index, Size { width, height: 0. });
                index += 1;
                Some(item.width)
            });
        }
        let widths = self.segment_widths.as_mut()?.entry(e).or_default();
        widths.clear();
        for (index, label) in titles.labels.iter().enumerate() {
            let width = self.host.segment_width(label, titles.font_size())?;
            widths.push(titles.item(index, Size { width, height: 0. }).width);
        }
        let mut measured = widths.iter().copied();
        titles.measure(tree.style(e), max_width, |_, _| measured.next())
    }

    fn media(&mut self, _: &Tree, e: u32, offered: Size) -> Option<Size> {
        self.host.page_media(self.bound[e as usize].instance, offered, self.session)
    }

    fn text(&mut self, tree: &Tree, e: u32, max_width: f64) -> TextAnswer {
        self.answer(tree, e, max_width).unwrap_or_else(|error| {
            self.failure.get_or_insert(error);
            TextAnswer {
                size: Size::default(),
                reusable: false,
            }
        })
    }

    fn text_size_only(&self) -> bool {
        !self.frames_only && self.host.text_size_only()
    }

    fn text_broke(&mut self, _: &Tree, e: u32) -> Option<bool> {
        if let Some(layout) = self.ready_host_text(e) {
            return Some(layout.lines > 1);
        }
        self.host.text_broke(self.identity(e)?)
    }

    fn first_baseline(&mut self, _: &Tree, e: u32) -> Option<f64> {
        if let Some(layout) = self.ready_host_text(e) {
            return layout.baseline;
        }
        self.host.text_baseline(self.session, self.bound[e as usize].instance)
    }

    fn field_baseline(&mut self, _: &Tree, e: u32, height: f64) -> Option<f64> {
        self.host.field_baseline(self.session, self.bound[e as usize].instance, height)
    }

    fn image(&mut self, tree: &Tree, e: u32) -> Size {
        let (instance, props) = self.properties(e);
        let style = tree.style(e);
        let given = |side: f64| side.is_finite().then_some(side);
        if self.host.page_image_uses_session() {
            return self.host.page_image(
                ImageItem {
                    name: "",
                    width: given(style.width),
                    height: given(style.height),
                    instance,
                },
                self.session,
            );
        }
        let name = last(props, &[IMAGE]).map(|v| self.session.values().text(v));
        match name.transpose() {
            Ok(name) => self.host.page_image(
                ImageItem {
                    name: name.as_deref().unwrap_or(""),
                    width: given(style.width),
                    height: given(style.height),
                    instance,
                },
                self.session,
            ),
            Err(error) => {
                self.failure.get_or_insert(error);
                Size::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary::DecodeProfile;
    use crate::document::decode;
    use crate::model::Trust;
    use crate::session::Event;

    fn add_group(page: &mut PageLayout, index: u32) -> u32 {
        let instance = Instance {
            identity: InstanceId(index as u64),
            node: crate::model::NodeId(0),
            kind: Kind::Group as u8,
            parent: None,
            row_key: None,
            row_index: None,
            properties: Default::default(),
            locals: Default::default(),
        };
        page.create_at(&instance, index)
    }

    fn capacities(page: &PageLayout) -> [usize; 3] {
        [page.layout.tree.nodes.capacity(), page.bound.capacity(), page.paints.capacity()]
    }

    #[test]
    fn a_batch_of_entering_rows_only_needs_room_for_nodes_it_cannot_recycle() {
        let mut page = PageLayout::default();
        page.reserve_instances(64);
        let initial = capacities(&page);
        let nodes: Vec<_> = (0..64).map(|i| add_group(&mut page, i)).collect();
        assert_eq!(capacities(&page), initial);
        page.layout.tree.remove_batch(&nodes[..48]);
        page.layout.tree.recycle();
        page.dirty.elements.clear();
        page.reserve_instances(48);
        assert_eq!(capacities(&page), initial);
        page.reserve_instances(97);
        let reserved = capacities(&page);
        assert!(reserved.iter().all(|&n| (113..=128).contains(&n)));
        for i in 64..161 {
            add_group(&mut page, i);
        }
        assert_eq!(capacities(&page), reserved);
        assert_eq!(page.layout.tree.live_count(), 113);
        assert_eq!(page.dirty.elements.len(), 97);
    }

    #[test]
    fn a_large_page_grows_in_steps_and_accounts_for_recycled_rows() {
        let mut page = PageLayout::default();
        page.reserve_instances(2048);
        let nodes: Vec<_> = (0..2048).map(|i| add_group(&mut page, i)).collect();
        page.layout.tree.remove_batch(&nodes[..128]);
        page.layout.tree.recycle();
        page.reserve_instances(128);
        assert_eq!(capacities(&page), [2048; 3]);
        page.reserve_instances(1152);
        let reserved = capacities(&page);
        assert_eq!(reserved, [3072; 3]);
        for i in 2048..3200 {
            add_group(&mut page, i);
        }
        assert_eq!(page.layout.tree.live_count(), 3072);
        assert_eq!(capacities(&page), reserved);
        page.reserve_instances(1);
        assert_eq!(capacities(&page), [4096; 3]);
    }

    #[test]
    fn a_local_batch_reads_only_the_changed_hints() {
        let keys: Vec<_> = (0..3000).collect();
        let mut facts = RowFacts::default();
        facts.heights = vec![40.; 3000];
        let mut learned = Learned {
            facts,
            previous_heights: PreviousHints::Changes(vec![
                HintChange::Row(200, 41.),
                HintChange::Row(202, 43.),
            ]),
            edit: Some(Edit { start: 200, old_end: 203, new_end: 203 }),
            in_place: true,
            revision: 1,
            version: 1,
        };
        let previous = learned.take_previous_heights(3000, 3000);
        assert!(matches!(previous, Some(PreviousHints::Changes(_))));
        let mut rows = crate::layout::rows::Rows::default();
        rows.elements = vec![NIL; 3000];
        rows.heights = vec![30.; 3000];
        rows.offsets = (0..3000).map(|i| i as f64 * 30.).collect();
        rows.valid = true;
        let calls = std::cell::Cell::new(0);
        rows.follow_with_hints(&keys, &keys, 3000, learned.edit, true, |at| {
            assert!(matches!(at, 200 | 202));
            calls.set(calls.get() + 1);
            learned.facts.heights[at]
        }, previous.as_ref());
        assert_eq!(calls.get(), 2);
        assert_eq!(rows.heights[200..203], [40., 30., 40.]);
    }

    #[test]
    fn an_animated_refresh_records_the_old_paint_only_when_it_changes() {
        let hex = include_str!("../../tests/fixtures/scene-naps-lent.txt").trim();
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut page = PageLayout::default();
        page.sync(&session).unwrap();
        let root = page.root();
        page.layout.tree.put(root, Frame { x: 0., y: 0., width: 420., height: 400. });
        page.movers.updates.records = true;
        page.refresh(&session, 0).unwrap();
        assert!(!page.movers.motions.contains_key(&root));
        page.paints[root as usize].opacity = 0.5;
        page.refresh(&session, 0).unwrap();
        assert!(page.movers.motions.contains_key(&root));
    }

    #[test]
    fn a_code_leaves_with_its_field_and_can_be_forgotten_before() {
        use crate::controls::code_entry::{CodeEntry, TypedCode};
        let hex = include_str!("../../tests/fixtures/scene-naps-lent.txt").trim();
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        for removes in [true, false] {
            let mut page = PageLayout::default();
            page.sync(&session).unwrap();
            let (gone, kept) = (page.identity(page.elements[1]), page.identity(page.elements[2]));
            for identity in [gone, kept] {
                page.codes.push(TypedCode { identity, entry: CodeEntry::default(), is_draft: true, is_focused: false });
                page.drafts.push(Draft {
                    field: DraftField::Private(identity, "pin".to_owned()),
                    text: "12".to_owned(),
                    search_binding: None,
                    search_binding_stale: false,
                });
            }
            if removes {
                page.removed.push(page.elements[1]);
                page.release();
            } else {
                page.forget_code(gone);
            }
            assert!(page.codes.iter().map(|code| code.identity).eq([kept]));
            assert!(page.drafts.iter().all(|draft| draft.field == DraftField::Private(kept, "pin".to_owned())));
            assert_eq!(page.drafts.len(), 1);
        }
    }

    #[test]
    fn learning_tracks_lists_that_enter_and_leave_with_a_row() {
        let hex = include_str!("../../tests/fixtures/nested-lists.txt").trim();
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let mut document = decode(&bytes, DecodeProfile::Bundled).unwrap();
        let root = document.tree.node(document.root).unwrap();
        let list = root.children.slice(&document.tree.children).unwrap()[0];
        document.tree.nodes[list.0 as usize].children.count = 1;
        let mut session = Session::open(document, Trust::App).unwrap();
        let mut page = PageLayout::default();
        page.learn(&mut session).unwrap();
        page.sync(&session).unwrap();
        let outer = page.identity(page.lists[0]);
        assert!(session.is_only_lazy_list(outer));
        assert!(!session.is_only_lazy_list(InstanceId(u64::MAX)));
        for range in [0..1, 1..3, 0..0, 1..1, 3..4] {
            session.step(&[Event::RowsWith(outer, range.clone(), &[])]).unwrap();
            page.note(&session);
            assert!(page.dirty.rows && !page.dirty.all);
            page.learn(&mut session).unwrap();
            let mut fresh = PageLayout::default();
            fresh.learn(&mut session).unwrap();
            assert_eq!(page.facts.len(), fresh.facts.len());
            assert_eq!(session.is_only_lazy_list(outer), range.is_empty());
            for (id, expected) in fresh.facts {
                assert_eq!(page.facts[&id].facts, expected.facts);
            }
            page.sync(&session).unwrap();
        }
        session.step(&[Event::RowsWith(outer, 4..5, &[])]).unwrap();
        session.step(&[Event::RowsWith(outer, 0..0, &[])]).unwrap();
        page.learn(&mut session).unwrap();
        assert!(page.dirty.all);
        assert_eq!(page.facts.len(), 1);
        assert!(page.facts.contains_key(&outer));
    }

    #[test]
    fn facts_of_an_edited_list_are_the_facts_of_all_its_rows() {
        use crate::session::Input;
        let hex = include_str!("../../tests/fixtures/row-facts.txt").trim();
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let mut dice = 7u64;
        let mut below = |limit: usize| {
            dice = dice.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (dice >> 33) as usize % limit.max(1)
        };
        for _ in 0..6 {
            let mut session = Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
            let mut page = PageLayout::default();
            page.learn(&mut session).unwrap();
            page.sync(&session).unwrap();
            let mut fresh_id = 100;
            for step in 0..300 {
                let count = page.facts.values().map(|l| l.facts.keys.len()).max().unwrap();
                let at = below(count);
                fresh_id += 1;
                let (name, args) = match below(if count > 8 { 9 } else { 5 }) {
                    0 | 1 => ("insert", [at, fresh_id]),
                    2 => ("day", [at, below(5)]),
                    3 => ("kind", [at, below(4)]),
                    4 => ("show", [below(40), 0]),
                    5 | 6 => ("move", [at, below(count)]),
                    _ => ("remove", [at, 1 + below(3)]),
                };
                session.step(&[Event::Handler(name, &args.map(|n| Input::Int(n as i64)))]).unwrap();
                page.learn(&mut session).unwrap();
                assert_eq!(page.facts.len(), 5);
                for (&id, learned) in &page.facts {
                    assert_eq!(learned.facts, session.row_facts(id).unwrap(), "step {step} {name} {args:?}");
                }
                page.sync(&session).unwrap();
            }
        }
    }

    #[test]
    fn lazy_by_identity_and_side_flags_survive_row_scroll_and_full_adopt() {
        let pages = include_str!("../../tests/fixtures/scroll-requests.txt");
        let hex = pages
            .lines()
            .filter_map(|line| line.strip_prefix("page ").filter(|h| h.starts_with("4c4f")))
            .find(|hex| {
                let bytes: Vec<_> = (0..hex.len())
                    .step_by(2)
                    .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                    .collect();
                let doc = decode(&bytes, DecodeProfile::Bundled).unwrap();
                let mut session = Session::open(doc, Trust::App).unwrap();
                let mut page = PageLayout::default();
                page.learn(&mut session).unwrap();
                page.sync(&session).unwrap();
                page.lists.len() == 1
            })
            .unwrap();
        let bytes: Vec<_> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        let document = decode(&bytes, DecodeProfile::Bundled).unwrap();
        let mut session = Session::open(document, Trust::App).unwrap();
        let mut page = PageLayout::default();
        page.learn(&mut session).unwrap();
        page.sync(&session).unwrap();
        assert!(!page.by_identity_synced);
        assert!(page.by_identity.is_empty());
        let list_elem = page.lists[0];
        let outer = page.identity(list_elem);
        assert_eq!(page.live(outer), Some(list_elem));
        assert_eq!(page.layout.tree.live_count(), page.elements.len());
        for range in [0..2, 1..3, 0..0] {
            session.step(&[Event::RowsWith(outer, range, &[])]).unwrap();
            page.learn(&mut session).unwrap();
            page.sync(&session).unwrap();
            assert!(!page.by_identity_synced);
            assert!(page.by_identity.is_empty());
            assert_eq!(page.live(outer), Some(list_elem));
            assert_eq!(page.layout.tree.live_count(), page.elements.len());
        }
        session.step(&[Event::RowsWith(outer, 0..2, &[])]).unwrap();
        session.step(&[Event::RowsWith(outer, 2..3, &[])]).unwrap();
        page.learn(&mut session).unwrap();
        page.sync(&session).unwrap();
        assert!(page.by_identity_synced);
        assert_eq!(page.by_identity.len(), page.elements.len());
        assert_eq!(page.live(outer), Some(list_elem));
        assert_eq!(page.layout.tree.live_count(), page.elements.len());

        page.relearned = true;
        let order = page.elements.as_ptr();
        page.adopt(session.instances(), &[]);
        assert_eq!(page.elements.as_ptr(), order);
        assert!(page.removed.is_empty());

        let mut changed = session.instances().to_vec();
        let row = changed.iter_mut().find_map(|i| i.row_index.as_mut()).unwrap();
        *row += 1;
        assert!(!page.matches(&changed, true));
        page.adopt(&changed, &[]);
        assert_eq!(page.elements.as_ptr(), order);

        changed.swap(0, 1);
        page.adopt(&changed, &[]);
        for (index, instance) in changed.iter().enumerate() {
            let e = page.elements[index];
            assert_eq!(page.identity(e), instance.identity);
            assert_eq!(page.bound[e as usize].instance, index as u32);
        }
        assert!(page.removed.is_empty());
    }

    #[test]
    fn animated_altered_narrow_sync_records_surviving_effects_and_tracks_side_effects() {
        use crate::session::Input;

        let parse_hex = |hex: &str| -> Vec<u8> {
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect()
        };

        let blur_bytes = parse_hex(concat!(
            "4c4f4f4d04000500017306616363656e740a6261636b67726f756e6402676f0001010300000207010000030006050806",
            "000306070700030007020000000605080600030007070200010106ac020100000102110004110005020a0003700b0003",
            "484d0100000200030a0003c8010b00038c011100050301000101040100000700",
        ));
        let mut blur_session =
            Session::open(decode(&blur_bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let mut blur_page = PageLayout::default();
        blur_page.sync(&blur_session).unwrap();
        assert!(!blur_page.effects.is_empty());
        for &e in &blur_page.elements {
            assert_eq!(
                blur_page.bound[e as usize].side & side::EFFECTS != 0,
                blur_page.effects.get(&e).is_some()
            );
        }
        blur_session.step(&[Event::Handler("go", &[Input::Int(1)])]).unwrap();
        blur_page.note(&blur_session);
        blur_page.sync(&blur_session).unwrap();
        assert!(blur_page.effects.is_empty());
        for &e in &blur_page.elements {
            assert_eq!(blur_page.bound[e as usize].side & side::EFFECTS, 0);
        }

        use crate::model::SlotId;
        use crate::session::ListOp;

        let hex = include_str!("../../tests/fixtures/kept-rows.txt").trim();
        let bytes = parse_hex(hex);
        let mut session =
            Session::open(decode(&bytes, DecodeProfile::Bundled).unwrap(), Trust::App).unwrap();
        let list_id = session
            .instances()
            .iter()
            .find_map(|i| session.lazy_rows(i.identity).map(|_| i.identity))
            .unwrap();
        let list_slot = SlotId(
            session
                .state()
                .iter()
                .position(|v| matches!(v, Value::List(_)))
                .unwrap() as u32,
        );
        session.step(&[Event::Rows(list_id, 0..6)]).unwrap();
        let mut narrow = PageLayout::default();
        let mut full = PageLayout::default();
        narrow.sync(&session).unwrap();
        full.sync(&session).unwrap();

        let target = narrow.elements[0];
        let mut seeded_fx = crate::display::Effects::default();
        seeded_fx.blur = 2.0;
        let seeded_fx = std::sync::Arc::new(seeded_fx);
        for page in [&mut narrow, &mut full] {
            for &e in &page.elements {
                page.layout.tree.put(e, Frame { x: 0., y: 0., width: 80., height: 24. });
            }
            page.effects.insert(target, seeded_fx.clone());
            page.bound[target as usize].side |= side::EFFECTS;
        }

        let Value::List(range) = session.state()[list_slot.0 as usize] else { panic!() };
        let item = session.values().list(range).unwrap()[4];
        let Value::Record(rec_id) = item else { panic!() };
        let (keys, items) = session.values().record(rec_id).unwrap();
        let pos = keys
            .iter()
            .position(|&k| session.values().string(k).unwrap() == "id")
            .unwrap();
        let Value::Int(moved_id) = items[pos] else { panic!() };
        let ops = [ListOp::Move {
            key: Input::Int(moved_id),
            to: 1,
            from: Some(4),
        }];
        session
            .step(&[
                Event::Animate(loom_motion::Curve::named("easeOut", 0.25, 0.0)),
                Event::ListOps {
                    slot: list_slot,
                    field: None,
                    generation: None,
                    ops: &ops,
                },
            ])
            .unwrap();
        assert!(session.animation_ms() > 0);
        assert!(session.changed().is_none());
        assert!(session.altered().is_some());

        narrow.note(&session);
        assert!(!narrow.dirty.all);
        assert!(narrow.dirty.rows);
        narrow.movers.updates.records = true;
        narrow.sync(&session).unwrap();

        full.note(&session);
        full.dirty.all = true;
        full.movers.updates.records = true;
        full.sync(&session).unwrap();

        assert!(narrow.movers.motions.contains_key(&target));
        assert_eq!(
            narrow.movers.motions.contains_key(&target),
            full.movers.motions.contains_key(&target)
        );
        assert_eq!(narrow.movers.motions.len(), full.movers.motions.len());
        for &e in &narrow.elements {
            assert_eq!(
                narrow.bound[e as usize].side & side::EFFECTS != 0,
                narrow.effects.get(&e).is_some()
            );
        }
    }
}
