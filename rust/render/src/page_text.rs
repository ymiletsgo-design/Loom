pub use loom_runtime::layout::tree::bit::RTL;
pub use loom_runtime::controls::{caret_places, field, field_display, field_drag, field_geometry, field_speech, input_keys, keyboard, tokens, typing};
pub use loom_runtime::controls::field_label::FieldLines;
use crate::{
    Frame, TableRange,
    field_view::FieldView,
    list::{Error, MAX_COMMANDS, Picture, Revision, TextLine},
    runtime::{Align, DisplayLayer, Op, Rgba, Size},
    search_icon::IconMark,
    search_slide::SearchSlides,
};
use loom_runtime::{
    display::{Command, KeptRange, Step},
    identity::InstanceId, model::Value, page::Snapshot, session::{EvaluatedProperty, Session}, values::Values,
};

pub fn field_clip(
    layout: &crate::runtime::PageLayout,
    layer: &DisplayLayer,
    frame: Frame,
    images: &[Picture],
    icons: &[IconMark],
) -> Option<Frame> {
    use loom_runtime::layout::tree::{Kind, bit};
    let shows_prompt = layout.active_field(layer.instance).is_some_and(|field| field.edit.text().is_empty());
    match layout.layout.tree.nodes.get(layer.element as usize)?.kind {
        Kind::SearchField if shows_prompt => Some(layer.frame),
        Kind::SearchField if images.len() + icons.len() > 0 => Some(crate::search_field::SearchField::clip(
            layer.frame, layout.layout.tree.n(layer.element).has(bit::RTL), layout.search_is_loading(layer.element), images, icons,
        )),
        Kind::TextField | Kind::SearchField | Kind::TokenField => Some(frame),
        _ => None,
    }
}

pub fn icon_clip(
    layout: &crate::runtime::PageLayout,
    layer: &DisplayLayer,
    images: &[Picture],
    icons: &[IconMark],
) -> Option<(std::ops::Range<usize>, Frame)> {
    use loom_runtime::layout::tree::Kind;
    let clipped = match layout.layout.tree.nodes.get(layer.element as usize)?.kind {
        Kind::SearchField => {
            let magnifier = crate::search_field::SearchField::magnifier(images, icons)?;
            magnifier..magnifier + 1
        }
        Kind::TokenField => 0..images.len() + icons.len(),
        _ => return None,
    };
    Some((clipped, layer.frame))
}

pub struct TextRequest<'a> {
    kind: u8,
    pub identity: InstanceId,
    pub instance: u32,
    pub text: String,
    pub spans: Value,
    pub properties: &'a [EvaluatedProperty],
    pub font: crate::page_font::PageFont<'a>,
    pub smooth_fonts: bool,
    pub span_values: Values<'a>,
    pub values: Values<'a>,
    pub inner: Frame,
    pub color: Rgba,
    pub suffix: Option<(usize, Rgba)>,
    pub alignment: Align,
    pub natural: bool,
    pub indents_from_right: bool,
    pub is_keyframed: bool,
    pub uncovered: f64,
    pub reveal: Option<crate::runtime::TextReveal>,
}

#[derive(Clone, Copy)]
pub struct TextPlace {
    pub inner: Frame,
    pub color: Rgba,
    pub suffix: Option<(usize, Rgba)>,
    pub alignment: Align,
    pub natural: bool,
    pub indents_from_right: bool,
    pub uncovered: f64,
    pub reveal: Option<crate::runtime::TextReveal>,
}

#[derive(Clone, Copy)]
pub struct KeptText {
    pub identity: InstanceId,
    pub before: u32,
    pub command: u32,
}

#[derive(Clone, Copy)]
pub struct TextFastKey {
    pub command: u32,
    pub identity: InstanceId,
    pub element: u32,
    pub instance: u32,
    pub kind: u8,
    pub session_revision: u64,
    pub reused_row: bool,
    pub frame: Frame,
    pub local: Frame,
    pub inner: Frame,
    pub color: Rgba,
    pub alignment: Align,
    pub natural: bool,
    pub indents_from_right: bool,
    pub uncovered: f64,
    pub reveal: Option<crate::runtime::TextReveal>,
}

pub struct TextLayerKey<'a> {
    pub fast: TextFastKey,
    pub font: crate::page_font::PageFont<'a>,
    pub properties: &'a [EvaluatedProperty],
    pub values: Values<'a>,
}

pub fn requested<T>(
    session: &Session<'_>,
    instance: u32,
    properties: &[EvaluatedProperty],
    text: String,
    spans: Value,
    place: TextPlace,
    visit: impl FnOnce(TextRequest<'_>) -> T,
) -> Result<T, Error> {
    let font = crate::page_font::PageFont::read(session, instance)?;
    requested_with_font(session, instance, properties, font, text, spans, place, visit)
}

fn smooth_fonts(values: Values<'_>, properties: &[EvaluatedProperty]) -> Result<bool, Error> {
    let smooth = properties.iter().rev()
        .find(|p| p.key == 145 && p.action.is_none())
        .map(|p| values.truth(p.value));
    Ok(smooth.transpose().map_err(|_| Error::Index)?.unwrap_or(false))
}

pub fn requested_with_font<T>(
    session: &Session<'_>,
    instance: u32,
    properties: &[EvaluatedProperty],
    font: crate::page_font::PageFont<'_>,
    text: String,
    spans: Value,
    place: TextPlace,
    visit: impl FnOnce(TextRequest<'_>) -> T,
) -> Result<T, Error> {
    let item = session.instances().get(instance as usize).ok_or(Error::Index)?;
    let owner = (item.kind, item.identity, instance);
    owned(owner, session.values(), properties, font, text, spans, place, visit)
}

pub fn requested_alone<T>(
    values: Values<'_>,
    properties: &[EvaluatedProperty],
    font: crate::page_font::PageFont<'_>,
    text: String,
    spans: Value,
    place: TextPlace,
    visit: impl FnOnce(TextRequest<'_>) -> T,
) -> Result<T, Error> {
    let owner = (crate::Kind::Text as u8, InstanceId(0), 0);
    owned(owner, values, properties, font, text, spans, place, visit)
}

fn owned<T>(
    (kind, identity, instance): (u8, InstanceId, u32),
    values: Values<'_>,
    properties: &[EvaluatedProperty],
    font: crate::page_font::PageFont<'_>,
    text: String,
    spans: Value,
    place: TextPlace,
    visit: impl FnOnce(TextRequest<'_>) -> T,
) -> Result<T, Error> {
    let style = properties
        .iter()
        .rev()
        .find(|p| p.key == 67 && p.action.is_none())
        .map_or(Value::Null, |p| p.value);
    let smooth_fonts = smooth_fonts(values, properties)?;
    values
        .with_markdown_runs(style, text, spans, |text, spans, span_values| {
            visit(TextRequest {
                kind,
                identity,
                instance,
                text,
                spans,
                properties,
                font,
                smooth_fonts,
                span_values,
                values,
                inner: place.inner,
                color: place.color,
                suffix: place.suffix,
                alignment: place.alignment,
                natural: place.natural,
                indents_from_right: place.indents_from_right,
                is_keyframed: false,
                uncovered: place.uncovered,
                reveal: place.reveal,
            })
        })
        .map_err(|_| Error::Resource)
}

fn block_shift(free: f64, alignment: Align, smooth: bool) -> f64 {
    match alignment {
        Align::Center if smooth => free / 2.,
        Align::Center => (free / 2.).round(),
        Align::End => free,
        _ => 0.,
    }
}

impl TextRequest<'_> {
    pub fn changes_content(&self) -> bool {
        self.properties.iter().any(|p| p.key == 149 && p.action.is_none())
    }

    pub fn content_transition(&self) -> &str {
        match self.properties.iter().rev().find(|p| p.key == 149 && p.action.is_none()).map(|p| p.value) {
            Some(Value::String(id)) => self.values.string(id).unwrap_or_default(),
            _ => "",
        }
    }

    pub fn block_shift(&self, width: f64) -> f64 {
        block_shift((self.inner.width - width).max(0.), self.alignment, self.smooth_fonts)
    }

    pub fn block_origin(&self, size: crate::runtime::Size) -> [f64; 2] {
        let mut origin = self.origin(size.height);
        origin[0] += self.block_shift(size.width);
        origin
    }

    pub fn origin(&self, text_height: f64) -> [f64; 2] {
        [self.inner.x, self.inner.y + origin_offset(self.kind, self.inner.height, text_height)]
    }
}

fn origin_offset(kind: u8, inner_height: f64, text_height: f64) -> f64 {
    use loom_runtime::layout::tree::Kind;

    let center = (inner_height - text_height) * 0.5;
    if matches!(Kind::from_code(kind), Some(Kind::SearchField | Kind::TokenField)) {
        center
    } else {
        center.round().max(0.)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlockPart {
    Rect { radii: [f32; 4], group: u32 },
    Fillet { left: bool, top: bool, group: u32 },
}

#[derive(Clone, Copy, Debug)]
pub struct TextBackground {
    pub frame: Frame,
    pub radius: f32,
    pub color: u32,
    pub covers_text: bool,
    pub block: Option<BlockPart>,
}

impl TextBackground {
    pub fn valid(self) -> bool {
        crate::list::frame_ok(self.frame)
            && self.radius.is_finite()
            && self.radius >= 0.
            && match self.block {
                Some(BlockPart::Rect { radii, .. }) => radii.iter().all(|r| r.is_finite() && *r >= 0.),
                _ => true,
            }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct QuoteBox {
    pub frame: Frame,
    pub fill: crate::runtime::Rgba,
    pub bar: crate::quote_bar::QuoteBar,
    pub header: Option<crate::runtime::Rgba>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TurnedLine {
    pub origin: [f64; 2],
    pub turn: crate::geometry::Affine,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextBody {
    pub top: f64,
    pub height: f64,
    pub rows: Vec<[f64; 2]>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextBands {
    sides: [f64; 2],
    cuts: Vec<f64>,
}

impl TextBands {
    const OUTSET: f64 = 64.;

    pub fn new(text: Frame, rows: &[crate::inline::Band]) -> Self {
        let cut = |pair: &[crate::inline::Band]| {
            (pair[0].origin[1] + pair[0].descent + pair[1].origin[1] - pair[1].ascent) / 2.
        };
        Self {
            sides: [text.x - Self::OUTSET, text.x + text.width + Self::OUTSET],
            cuts: std::iter::once(text.y - Self::OUTSET)
                .chain(rows.windows(2).map(cut))
                .chain([text.y + text.height + Self::OUTSET])
                .collect(),
        }
    }

    pub fn shift(&mut self, [x, y]: [f64; 2]) {
        self.sides = self.sides.map(|side| side + x);
        self.cuts.iter_mut().for_each(|cut| *cut += y);
    }

    pub fn frame(&self, lines: &std::ops::Range<usize>) -> Option<Frame> {
        let [left, right] = self.sides;
        let (top, bottom) = self.cuts.get(lines.start).zip(self.cuts.get(lines.end))?;
        Some(Frame { x: left, y: *top, width: right - left, height: (bottom - top).max(0.) })
    }
}

#[derive(Clone, Debug, Default)]
pub struct Decorations {
    quotes: Vec<QuoteBox>,
    backgrounds: Vec<TextBackground>,
    spoilers: Vec<Frame>,
}

impl Decorations {
    pub fn shift(&mut self, [x, y]: [f64; 2]) {
        let quotes = self.quotes.iter_mut().map(|quote| &mut quote.frame);
        let backgrounds = self.backgrounds.iter_mut().map(|background| &mut background.frame);
        for frame in quotes.chain(backgrounds).chain(&mut self.spoilers) {
            frame.x += x;
            frame.y += y;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextPart {
    pub lines: TableRange,
    pub quotes: TableRange,
    pub backgrounds: TableRange,
    pub spoilers: TableRange,
    pub band: Option<Frame>,
    pub clip: Option<Frame>,
    pub opacity: f64,
    pub uncovered: f64,
    pub turned: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextParts<'a> {
    pub parts: &'a [TextPart],
    pub dissolved: Option<f32>,
}

pub struct TextOutput<'a> {
    first_line: usize,
    view: Frame,
    clip: &'a mut Option<Frame>,
    first_background: usize,
    first_spoiler: usize,
    first_picture: usize,
    emoji: &'a mut usize,
    first_icon: usize,
    first_quote: usize,
    quotes: &'a mut Vec<QuoteBox>,
    backgrounds: &'a mut Vec<TextBackground>,
    spoilers: &'a mut Vec<Frame>,
    lines: &'a mut Vec<TextLine>,
    turns: &'a mut Vec<TurnedLine>,
    body: TextBody,
    bands: TextBands,
    first_part: usize,
    parts: &'a mut Vec<TextPart>,
    pictures: &'a mut Vec<Picture>,
    icons: &'a mut Vec<IconMark>,
    slides: &'a mut SearchSlides,
    active: Option<&'a field_display::ActiveField>,
    view_of_field: &'a mut FieldView,
    shift: &'a mut f64,
    dissolved: &'a mut Option<f32>,
    outset: f64,
    reveal_bands: &'a mut Option<Vec<Frame>>,
}

pub const OUTSET: [f64; 2] = [2., 3.];

fn text_outset(bounds: Frame, lines: impl Iterator<Item = (f64, f64)>, backgrounds: &[TextBackground]) -> f64 {
    let figures = backgrounds.iter().map(|b| (b.frame.y, b.frame.y + b.frame.height));
    lines.chain(figures).fold(OUTSET[1], |pad, (top, bottom)| {
        pad.max(bounds.y - top).max(bottom - (bounds.y + bounds.height))
    }).ceil()
}

fn text_clip(view: Frame, bounds: Frame, lines: impl Iterator<Item = (f64, f64)>, backgrounds: &[TextBackground]) -> Option<Frame> {
    if view.width <= 0. || view.height <= 0. {
        return Some(Frame::default());
    }
    if bounds.x >= view.x - OUTSET[0] && bounds.y >= view.y - OUTSET[1]
        && bounds.x + bounds.width <= view.x + view.width + OUTSET[0]
        && bounds.y + bounds.height <= view.y + view.height + OUTSET[1]
    {
        return None;
    }
    let pad = text_outset(bounds, lines, backgrounds);
    Some(Frame {
        x: view.x - OUTSET[0],
        y: view.y - pad,
        width: view.width + 2. * OUTSET[0],
        height: view.height + 2. * pad,
    })
}

impl<'a> TextOutput<'a> {
    pub fn view(&self) -> Frame {
        self.view
    }

    pub fn place_reveal_bands(&mut self, bands: Option<Vec<Frame>>) {
        *self.reveal_bands = bands;
    }

    pub fn current_reveal_bands(&self) -> Option<&[Frame]> {
        self.reveal_bands.as_deref()
    }

    pub fn active_field(&self) -> Option<&'a field_display::ActiveField> {
        self.active
    }

    pub fn take_lines(&mut self) -> Vec<TextLine> {
        self.lines.split_off(self.first_line)
    }

    pub fn take_decorations(&mut self) -> Decorations {
        Decorations {
            quotes: self.quotes.split_off(self.first_quote),
            backgrounds: self.backgrounds.split_off(self.first_background),
            spoilers: self.spoilers.split_off(self.first_spoiler),
        }
    }

    pub fn decorate(&mut self, decorations: &Decorations, [x, y]: [f64; 2]) -> Result<(), Error> {
        let moved = |frame: Frame| Frame { x: frame.x + x, y: frame.y + y, ..frame };
        for &quote in &decorations.quotes {
            self.quote(QuoteBox { frame: moved(quote.frame), ..quote })?;
        }
        for &background in &decorations.backgrounds {
            self.background(TextBackground { frame: moved(background.frame), ..background })?;
        }
        decorations.spoilers.iter().try_for_each(|&spoiler| self.spoiler(moved(spoiler)))
    }

    fn written(&self) -> [usize; 4] {
        [
            self.written_lines().len(),
            self.written_quotes().len(),
            self.written_backgrounds().len(),
            self.written_spoilers().len(),
        ]
    }

    pub fn part(&mut self, look: TextPart, write: impl FnOnce(&mut Self) -> Result<(), Error>) -> Result<(), Error> {
        if self.parts.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        let before = self.written();
        write(self)?;
        let after = self.written();
        let [lines, quotes, backgrounds, spoilers] = std::array::from_fn(|table| TableRange {
            start: before[table] as u32,
            count: (after[table] - before[table]) as u32,
        });
        self.parts.push(TextPart { lines, quotes, backgrounds, spoilers, ..look });
        Ok(())
    }

    pub fn same_part(&mut self, look: TextPart) -> Result<(), Error> {
        let &TextPart { lines, quotes, backgrounds, spoilers, .. } = self.parts[self.first_part..].last().ok_or(Error::Index)?;
        if self.parts.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.parts.push(TextPart { lines, quotes, backgrounds, spoilers, ..look });
        Ok(())
    }

    pub fn dissolve(&mut self, progress: f32) {
        *self.dissolved = Some(progress);
    }

    pub fn take_parts(&mut self) -> (Vec<TextPart>, Option<f32>) {
        (self.parts.split_off(self.first_part), self.dissolved.take())
    }

    pub fn place_bands(&mut self, bands: TextBands) {
        self.bands = bands;
    }

    pub fn take_bands(&mut self) -> TextBands {
        std::mem::take(&mut self.bands)
    }

    pub fn place_body(&mut self, body: TextBody) {
        self.body = body;
    }

    pub fn body(&self) -> &TextBody {
        &self.body
    }

    pub fn turned(&mut self, line: TextLine, turn: TurnedLine) -> Result<(), Error> {
        if !(turn.turn.is_finite() && turn.origin.iter().all(|v| v.is_finite())) {
            return Err(Error::Geometry);
        }
        self.line(line)?;
        self.turns.push(turn);
        Ok(())
    }

    pub fn written_lines(&self) -> &[TextLine] {
        &self.lines[self.first_line..]
    }

    pub fn written_backgrounds(&self) -> &[TextBackground] {
        &self.backgrounds[self.first_background..]
    }

    pub fn written_spoilers(&self) -> &[Frame] {
        &self.spoilers[self.first_spoiler..]
    }

    pub fn written_pictures(&self) -> &[Picture] {
        &self.pictures[self.first_picture..]
    }

    pub fn written_quotes(&self) -> &[QuoteBox] {
        &self.quotes[self.first_quote..]
    }

    pub fn current_clip(&self) -> Option<Frame> {
        *self.clip
    }

    pub fn set_clip(&mut self, clip: Option<Frame>) {
        *self.clip = clip;
    }

    pub fn fit<L: Iterator<Item = (f64, f64)>>(&mut self, bounds: Frame, lines: impl Fn() -> L, streams: bool) {
        let backgrounds = &self.backgrounds[self.first_background..];
        if streams {
            self.outset = text_outset(bounds, lines(), backgrounds);
        }
        *self.clip = text_clip(self.view, bounds, lines(), backgrounds);
    }

    pub fn outset(&self) -> f64 {
        self.outset
    }

    pub fn quote(&mut self, quote: QuoteBox) -> Result<(), Error> {
        if !crate::list::frame_ok(quote.frame) {
            return Err(Error::Geometry);
        }
        if self.quotes.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.quotes.push(quote);
        Ok(())
    }

    pub fn spoiler(&mut self, frame: Frame) -> Result<(), Error> {
        if !crate::list::frame_ok(frame) {
            return Err(Error::Geometry);
        }
        if self.spoilers.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.spoilers.push(frame);
        Ok(())
    }

    pub fn background(&mut self, background: TextBackground) -> Result<(), Error> {
        if !background.valid() { return Err(Error::Geometry); }
        if self.backgrounds.len() >= MAX_COMMANDS { return Err(Error::Limit); }
        self.backgrounds.push(background);
        Ok(())
    }

    pub fn line(&mut self, line: TextLine) -> Result<(), Error> {
        if !line.valid() {
            return Err(Error::Geometry);
        }
        if self.lines.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.lines.push(line);
        Ok(())
    }
    pub fn attachment(&mut self, picture: Picture) -> Result<(), Error> {
        if !picture.valid() {
            return Err(Error::Geometry);
        }
        if self.pictures.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.pictures.push(picture);
        Ok(())
    }

    pub fn emoji(&mut self, picture: Picture) -> Result<(), Error> {
        self.attachment(picture)?;
        *self.emoji += 1;
        Ok(())
    }

    pub fn slide_search(&mut self, id: InstanceId, x: f64, focused: bool) -> f64 {
        self.slides.offset(id, x, focused)
    }

    pub fn field_shift(
        &mut self,
        area: Frame,
        size: Size,
        shape: &impl field_geometry::ShapedField,
        lines: &[field_geometry::Line],
        height: [f64; 2],
        has_suffix: bool,
    ) -> Option<field_drag::FieldRoom> {
        Some(self.view_of_field.shift(self.active?, area, size, shape, lines, height, has_suffix))
    }

    pub fn written_icons(&self) -> &[IconMark] {
        &self.icons[self.first_icon..]
    }

    pub fn shift_query(&mut self, shift: f64) {
        *self.shift = shift;
    }

    pub fn icon(&mut self, icon: IconMark) -> Result<(), Error> {
        if !icon.valid() {
            return Err(Error::Geometry);
        }
        if self.icons.len() >= MAX_COMMANDS {
            return Err(Error::Limit);
        }
        self.icons.push(icon);
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Entry {
    instance: u32,
    lines: TableRange,
    turns: TableRange,
    pictures: TableRange,
    emoji: usize,
    icons: TableRange,
    backgrounds: TableRange,
    spoilers: TableRange,
    quotes: TableRange,
    clip: Option<Frame>,
    shift: f64,
    parts: TableRange,
    dissolved: Option<f32>,
    reveal_bands: Option<TableRange>,
}

#[derive(Clone, Copy)]
struct Letters {
    instance: u32,
    copy: u8,
    lines: TableRange,
    offset: f64,
    tint: Option<u32>,
}

#[derive(Clone, Copy)]
pub struct ShownLetters<'a> {
    pub lines: &'a [TextLine],
    pub offset: f64,
    pub tint: Option<u32>,
}

#[derive(Default)]
pub struct PageText {
    fresh: Vec<u32>,
    keeps: bool,
    revision: Option<Revision>,
    letters: Vec<Letters>,
    backgrounds: Vec<TextBackground>,
    spoilers: Vec<Frame>,
    quotes: Vec<QuoteBox>,
    entries: Vec<Entry>,
    lines: Vec<TextLine>,
    turns: Vec<TurnedLine>,
    parts: Vec<TextPart>,
    pictures: Vec<Picture>,
    icons: Vec<IconMark>,
    reveal_bands: Vec<Frame>,
    slides: SearchSlides,
    field: FieldView,
    font_slots: Vec<u16>,
}

fn appended(start: usize, end: usize) -> Result<TableRange, Error> {
    if end > MAX_COMMANDS || start > end {
        return Err(Error::Limit);
    }
    Ok(TableRange {
        start: start as u32,
        count: (end - start) as u32,
    })
}

fn push_reveal_bands(into: &mut Vec<Frame>, bands: Option<Vec<Frame>>) -> Result<Option<TableRange>, Error> {
    let Some(bands) = bands else { return Ok(None) };
    let start = into.len();
    into.extend(bands);
    appended(start, into.len()).map(Some)
}

#[derive(Clone, Copy)]
pub struct TextLayer<'a> {
    pub lines: &'a [TextLine],
    pub turns: &'a [TurnedLine],
    pub attachments: &'a [Picture],
    pub emoji: usize,
    pub icons: &'a [IconMark],
    pub backgrounds: &'a [TextBackground],
    pub spoilers: &'a [Frame],
    pub quotes: &'a [QuoteBox],
    pub clip: Option<Frame>,
}

impl PageText {
    pub fn prepare(
        &mut self,
        s: &Snapshot<'_, '_>,
        mut shape: impl FnMut(TextRequest<'_>, &mut TextOutput<'_>) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        self.prepare_layers(s, |_, _, request, output| shape(request, output))
    }

    pub fn prepare_layers(
        &mut self,
        s: &Snapshot<'_, '_>,
        mut shape: impl FnMut(&DisplayLayer, Option<FieldLines>, TextRequest<'_>, &mut TextOutput<'_>) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        self.prepare_layers_cached(
            s,
            &[],
            &mut (),
            |_, _, _, _| Ok(false),
            |_, _, _, _| Ok(false),
            |_, _, _| Ok(false),
            |_, layer, field_lines, request, _, output| shape(layer, field_lines, request, output),
        )
    }

    pub fn prepare_layers_cached<C>(
        &mut self,
        s: &Snapshot<'_, '_>,
        kept: &[KeptRange],
        cache: &mut C,
        mut reuse_kept: impl FnMut(&mut C, &DisplayLayer, KeptText, &mut TextOutput<'_>) -> Result<bool, Error>,
        mut reuse_fast: impl FnMut(
            &mut C,
            &DisplayLayer,
            &TextFastKey,
            &mut TextOutput<'_>,
        ) -> Result<bool, Error>,
        mut reuse: impl FnMut(&mut C, &TextLayerKey<'_>, &mut TextOutput<'_>) -> Result<bool, Error>,
        mut shape: impl FnMut(
            &mut C,
            &DisplayLayer,
            Option<FieldLines>,
            TextRequest<'_>,
            Option<&TextLayerKey<'_>>,
            &mut TextOutput<'_>,
        ) -> Result<(), Error>,
    ) -> Result<bool, Error> {
        self.keeps = false;
        let stamp = Revision::from(s);
        if self.revision == Some(stamp) {
            return Ok(false);
        }
        self.revision = None;
        self.entries.clear();
        self.keeps = !kept.is_empty();
        self.fresh.clear();
        self.letters.clear();
        self.quotes.clear();
        self.backgrounds.clear();
        self.spoilers.clear();
        self.lines.clear();
        self.turns.clear();
        self.parts.clear();
        self.pictures.clear();
        self.icons.clear();
        self.reveal_bands.clear();
        self.font_slots.clear();
        self.slides.begin(s.session_id, s.layout);
        let mut fonts = Vec::with_capacity(8);
        let session_revision = s.session.revision();
        let reused = if s.session.rearranged().is_some() {
            s.session.reused_instances()
        } else {
            &[]
        };
        crate::scene_content::visit_text(s.display, kept, |layer, op, command, before| {
            let Op::Text {
                frame,
                color,
                align,
            } = op
            else {
                return Ok(());
            };
            let item = s
                .session
                .instances()
                .get(layer.instance as usize)
                .ok_or(Error::Index)?;
            let reveal = s.display.drawing().and_then(|scene| scene.reveal(layer.instance));
            if let Some(before) = before.filter(|_| reveal.is_none()) {
                let (lines, backgrounds, spoilers) = (self.lines.len(), self.backgrounds.len(), self.spoilers.len());
                let quotes = self.quotes.len();
                let (mut clip, mut shift) = (None, 0.);
                let mut reveal_bands = None;
                let mut output = TextOutput {
                    first_line: lines,
                    view: layer.frame,
                    first_background: backgrounds,
                    first_spoiler: spoilers,
                    first_picture: self.pictures.len(),
                    emoji: &mut 0,
                    first_icon: self.icons.len(),
                    clip: &mut clip,
                    backgrounds: &mut self.backgrounds,
                    spoilers: &mut self.spoilers,
                    first_quote: quotes,
                    quotes: &mut self.quotes,
                    lines: &mut self.lines,
                    turns: &mut self.turns,
                    body: TextBody::default(),
                    bands: TextBands::default(),
                    first_part: self.parts.len(),
                    parts: &mut self.parts,
                    pictures: &mut self.pictures,
                    icons: &mut self.icons,
                    slides: &mut self.slides,
                    shift: &mut shift,
                    dissolved: &mut None,
                    outset: OUTSET[1],
                    reveal_bands: &mut reveal_bands,
                    active: None,
                    view_of_field: &mut self.field,
                };
                if reuse_kept(cache, layer, KeptText { identity: item.identity, before, command }, &mut output)? {
                    let empty = TableRange { start: 0, count: 0 };
                    self.entries.push(Entry {
                        instance: layer.instance,
                        lines: appended(lines, self.lines.len())?,
                        turns: empty,
                        pictures: empty,
                        emoji: 0,
                        icons: empty,
                        backgrounds: appended(backgrounds, self.backgrounds.len())?,
                        spoilers: appended(spoilers, self.spoilers.len())?,
                        quotes: appended(quotes, self.quotes.len())?,
                        clip,
                        shift,
                        parts: empty,
                        dissolved: None,
                        reveal_bands: None,
                    });
                    return Ok(());
                }
                self.fresh.push(command);
            }
            if s.layout.element(layer.instance as usize) != Some(layer.element) {
                return Err(Error::Index);
            }
            let props = item
                .properties
                .slice(s.session.properties())
                .ok_or(Error::Index)?;
            if loom_runtime::controls::field_capture::uses_host_text(
                item.kind,
                props,
                s.session.values(),
            )
            .map_err(|_| Error::Resource)?
            {
                let empty = TableRange { start: 0, count: 0 };
                self.entries.push(Entry {
                    instance: layer.instance,
                    lines: empty,
                    turns: empty,
                    pictures: empty,
                    emoji: 0,
                    icons: empty,
                    backgrounds: empty,
                    spoilers: empty,
                    quotes: empty,
                    clip: None,
                    shift: 0.,
                    parts: empty,
                    dissolved: None,
                    reveal_bands: None,
                });
                return Ok(());
            }
            let node = s.layout.layout.tree.n(layer.element);
            let frame = if node.kind == loom_runtime::layout::tree::Kind::Text {
                Frame { width: node.frame.width, height: node.frame.height, ..frame }
            } else {
                frame
            };
            let lines = self.lines.len();
            let turns = self.turns.len();
            let pictures = self.pictures.len();
            let icons = self.icons.len();
            let backgrounds = self.backgrounds.len();
            let spoilers = self.spoilers.len();
            let quotes = self.quotes.len();
            let mut emoji = 0;
            let mut clip = None;
            let mut shift = 0.;
            let parts = self.parts.len();
            let mut dissolved = None;
            let mut reveal_bands = None;
            let natural = s.layout.paint(layer.element).natural;
            let indents_from_right = s.layout.indents_from_right(layer.element);
            let uncovered = s.layout.uncovered(layer.element);
            let is_field = matches!(
                node.kind,
                loom_runtime::layout::tree::Kind::TextField
                    | loom_runtime::layout::tree::Kind::SearchField
                    | loom_runtime::layout::tree::Kind::TokenField
            );
            if !is_field {
                let padding = s.layout.insets(layer.element);
                let inner = Frame {
                    x: frame.x + padding.leading,
                    y: frame.y + padding.top,
                    width: (frame.width - padding.horizontal()).max(0.),
                    height: (frame.height - padding.vertical()).max(0.),
                };
                let reused_row = !reused.is_empty()
                    && reused
                        .binary_search_by(|r| {
                            if layer.instance < r.start {
                                std::cmp::Ordering::Greater
                            } else if layer.instance >= r.end {
                                std::cmp::Ordering::Less
                            } else {
                                std::cmp::Ordering::Equal
                            }
                        })
                        .is_ok();
                let fast = TextFastKey {
                    command,
                    identity: item.identity,
                    element: layer.element,
                    instance: layer.instance,
                    kind: item.kind,
                    session_revision,
                    reused_row,
                    frame,
                    local: s.layout.shifted_frame(layer.element),
                    inner,
                    color,
                    alignment: align,
                    natural,
                    indents_from_right,
                    uncovered,
                    reveal,
                };
                let mut output = TextOutput {
                    first_line: lines,
                    view: frame,
                    first_background: backgrounds,
                    first_spoiler: spoilers,
                    first_picture: pictures,
                    emoji: &mut emoji,
                    first_icon: icons,
                    clip: &mut clip,
                    backgrounds: &mut self.backgrounds,
                    spoilers: &mut self.spoilers,
                    first_quote: quotes,
                    quotes: &mut self.quotes,
                    lines: &mut self.lines,
                    turns: &mut self.turns,
                    body: TextBody::default(),
                    bands: TextBands::default(),
                    first_part: parts,
                    parts: &mut self.parts,
                    pictures: &mut self.pictures,
                    icons: &mut self.icons,
                    slides: &mut self.slides,
                    active: None,
                    view_of_field: &mut self.field,
                    shift: &mut shift,
                    dissolved: &mut dissolved,
                    outset: OUTSET[1],
                    reveal_bands: &mut reveal_bands,
                };
                if reuse_fast(cache, layer, &fast, &mut output)? {
                    self.entries.push(Entry {
                        instance: layer.instance,
                        lines: appended(lines, self.lines.len())?, turns: appended(turns, self.turns.len())?,
                        pictures: appended(pictures, self.pictures.len())?,
                        emoji,
                        icons: appended(icons, self.icons.len())?,
                        backgrounds: appended(backgrounds, self.backgrounds.len())?,
                        spoilers: appended(spoilers, self.spoilers.len())?,
                        quotes: appended(quotes, self.quotes.len())?,
                        clip,
                        shift,
                        parts: appended(parts, self.parts.len())?,
                        dissolved,
                        reveal_bands: push_reveal_bands(&mut self.reveal_bands, reveal_bands)?,
                    });
                    return Ok(());
                }
                if self.font_slots.is_empty() {
                    self.font_slots.resize(s.session.instances().len(), 0);
                }
                let font = crate::page_font::PageFont::read_indexed(
                    &mut self.font_slots,
                    &mut fonts,
                    s.session,
                    layer.instance,
                )?;
                let key = TextLayerKey {
                    fast,
                    font,
                    properties: props,
                    values: s.session.values(),
                };
                if reuse(cache, &key, &mut output)? {
                    self.entries.push(Entry {
                        instance: layer.instance,
                        lines: appended(lines, self.lines.len())?,
                turns: appended(turns, self.turns.len())?,
                        pictures: appended(pictures, self.pictures.len())?,
                        emoji,
                        icons: appended(icons, self.icons.len())?,
                        backgrounds: appended(backgrounds, self.backgrounds.len())?,
                        spoilers: appended(spoilers, self.spoilers.len())?,
                        quotes: appended(quotes, self.quotes.len())?,
                        clip,
                        shift,
                        parts: appended(parts, self.parts.len())?,
                        dissolved,
                        reveal_bands: push_reveal_bands(&mut self.reveal_bands, reveal_bands)?,
                    });
                    return Ok(());
                }
                let (text, spans) = s
                    .layout
                    .content(s.session, layer.instance)
                    .map_err(|_| Error::Resource)?;
                let place = TextPlace {
                    inner,
                    color,
                    suffix: None,
                    alignment: align,
                    natural,
                    indents_from_right,
                    uncovered,
                    reveal,
                };
                requested_with_font(s.session, layer.instance, props, font, text, spans, place, |request| {
                    shape(cache, layer, None, request, Some(&key), &mut output)
                })??;
            } else {
                if self.font_slots.is_empty() {
                    self.font_slots.resize(s.session.instances().len(), 0);
                }
                let font = crate::page_font::PageFont::read_indexed(
                    &mut self.font_slots,
                    &mut fonts,
                    s.session,
                    layer.instance,
                )?;
                let active = s.layout.active_field(layer.instance);
                if active.is_none() {
                    self.field.leave(item.identity);
                }
                let field =
                    loom_runtime::controls::field_label::FieldLabel::read(s.layout, s.session, layer)
                        .map_err(|_| Error::Resource)?;
                let field_lines = field.as_ref().and_then(|label| label.lines);
                let suffix = field.as_ref().and_then(|label| label.suffix);
                let (text, spans, inner) = if let Some(field) = field {
                    (field.text, Value::Null, field.frame)
                } else if node.kind == loom_runtime::layout::tree::Kind::TextField {
                    return Err(Error::Resource);
                } else {
                    let (text, spans) = s
                        .layout
                        .content(s.session, layer.instance)
                        .map_err(|_| Error::Resource)?;
                    let padding = s.layout.insets(layer.element);
                    (
                        text,
                        spans,
                        Frame {
                            x: frame.x + padding.leading,
                            y: frame.y + padding.top,
                            width: (frame.width - padding.horizontal()).max(0.),
                            height: (frame.height - padding.vertical()).max(0.),
                        },
                    )
                };
                let place = TextPlace {
                    inner,
                    color,
                    suffix,
                    alignment: align,
                    natural,
                    indents_from_right,
                    uncovered,
                    reveal: None,
                };
                requested_with_font(s.session, layer.instance, props, font, text, spans, place, |request| {
                    shape(
                        cache,
                        layer,
                        field_lines,
                        request,
                        None,
                        &mut TextOutput {
                            first_line: lines,
                            view: frame,
                            first_background: backgrounds,
                            first_spoiler: spoilers,
                            first_picture: pictures,
                            emoji: &mut emoji,
                            first_icon: icons,
                            clip: &mut clip,
                            backgrounds: &mut self.backgrounds,
                            spoilers: &mut self.spoilers,
                            first_quote: quotes,
                            quotes: &mut self.quotes,
                            lines: &mut self.lines,
                    turns: &mut self.turns,
                    body: TextBody::default(),
                    bands: TextBands::default(),
                    first_part: parts,
                    parts: &mut self.parts,
                            pictures: &mut self.pictures,
                            icons: &mut self.icons,
                            slides: &mut self.slides,
                            active,
                            view_of_field: &mut self.field,
                            shift: &mut shift,
                            dissolved: &mut dissolved,
                            outset: OUTSET[1],
                            reveal_bands: &mut reveal_bands,
                        },
                    )
                })??;
            }
            self.entries.push(Entry {
                instance: layer.instance,
                lines: appended(lines, self.lines.len())?,
                turns: appended(turns, self.turns.len())?,
                pictures: appended(pictures, self.pictures.len())?,
                emoji,
                icons: appended(icons, self.icons.len())?,
                backgrounds: appended(backgrounds, self.backgrounds.len())?,
                spoilers: appended(spoilers, self.spoilers.len())?,
                quotes: appended(quotes, self.quotes.len())?,
                clip,
                shift,
                parts: appended(parts, self.parts.len())?,
                dissolved,
                reveal_bands: push_reveal_bands(&mut self.reveal_bands, reveal_bands)?,
            });
            Ok(())
        })?;
        self.entries.sort_unstable_by_key(|item| item.instance);
        if self.entries.windows(2).any(|pair| pair[0].instance == pair[1].instance) {
            return Err(Error::Index);
        }
        self.prepare_letters(s, |layer, request, output| shape(cache, layer, None, request, None, output))?;
        self.revision = Some(stamp);
        Ok(true)
    }

    fn prepare_letters(
        &mut self,
        s: &Snapshot<'_, '_>,
        mut shape: impl FnMut(&DisplayLayer, TextRequest<'_>, &mut TextOutput<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let Some(scene) = s.display.drawing().filter(|scene| !scene.letters.is_empty()) else { return Ok(()) };
        let mut last: Option<(u32, TableRange, Rgba)> = None;
        for &Command { element, instance, step } in &scene.commands {
            let Step::Letters { text, copy, frame, color, align } = step else { continue };
            let offset = match copy {
                0 => 0.,
                _ => {
                    let copies = &s.layout.letters(element).ok_or(Error::Index)?.copies;
                    copies.get(usize::from(copy) - 1).ok_or(Error::Index)?[0]
                }
            };
            let (lines, ink) = match last {
                Some((known, lines, ink)) if known == text => (lines, ink),
                _ => {
                    let frame = Frame { y: frame.y - offset, ..frame };
                    let item = s.session.instances().get(instance as usize).ok_or(Error::Index)?;
                    if s.layout.element(instance as usize) != Some(element) {
                        return Err(Error::Index);
                    }
                    let properties = item.properties.slice(s.session.properties()).ok_or(Error::Index)?;
                    let own = s.layout.layout.tree.n(element).frame;
                    let layer = DisplayLayer { element, instance, frame, clip: frame, opacity: 1., ops: 0 };
                    let padding = s.layout.insets(element);
                    let request = TextRequest {
                        kind: item.kind,
                        identity: item.identity,
                        instance,
                        text: scene.letters.get(text as usize).ok_or(Error::Index)?.to_string(),
                        spans: Value::Null,
                        properties,
                        font: crate::page_font::PageFont::read(s.session, instance)?,
                        smooth_fonts: smooth_fonts(s.session.values(), properties)?,
                        span_values: s.session.values(),
                        values: s.session.values(),
                        inner: Frame {
                            x: frame.x + padding.leading,
                            y: frame.y + padding.top,
                            width: (own.width - padding.horizontal()).max(0.),
                            height: (own.height - padding.vertical()).max(0.),
                        },
                        color,
                        suffix: None,
                        alignment: align,
                        natural: s.layout.paint(element).natural,
                        indents_from_right: s.layout.indents_from_right(element),
                        is_keyframed: true,
                        uncovered: 0.,
                        reveal: None,
                    };
                    let first = self.lines.len();
                    shape(&layer, request, &mut TextOutput {
                        first_line: first,
                        view: frame,
                        clip: &mut None,
                        first_background: self.backgrounds.len(),
                        first_spoiler: self.spoilers.len(),
                        first_picture: self.pictures.len(),
                        emoji: &mut 0,
                        first_icon: self.icons.len(),
                        first_quote: 0,
                        quotes: &mut Vec::new(),
                        backgrounds: &mut self.backgrounds,
                        spoilers: &mut self.spoilers,
                        lines: &mut self.lines,
                        turns: &mut self.turns,
                        body: TextBody::default(),
                        bands: TextBands::default(),
                        first_part: self.parts.len(),
                        parts: &mut self.parts,
                        pictures: &mut self.pictures,
                        icons: &mut self.icons,
                        slides: &mut self.slides,
                        active: None,
                        view_of_field: &mut FieldView::default(),
                        shift: &mut 0.,
                        dissolved: &mut None,
                        outset: OUTSET[1],
                        reveal_bands: &mut None,
                    })?;
                    let lines = appended(first, self.lines.len())?;
                    last = Some((text, lines, color));
                    (lines, color)
                }
            };
            let tint = (color != ink).then(|| crate::runtime::packed(color, 1.));
            self.letters.push(Letters { instance, copy, lines, offset, tint });
        }
        self.letters.sort_unstable_by_key(|item| (item.instance, item.copy));
        if self.letters.windows(2).any(|pair| (pair[0].instance, pair[0].copy) == (pair[1].instance, pair[1].copy)) {
            return Err(Error::Index);
        }
        Ok(())
    }

    pub(crate) fn keeps(&self, commands: &std::ops::Range<u32>) -> bool {
        self.keeps && self.fresh.get(self.fresh.partition_point(|&at| at < commands.start)).is_none_or(|&at| at >= commands.end)
    }

    pub fn letters(&self, instance: u32, copy: u8) -> Result<ShownLetters<'_>, Error> {
        self.revision.ok_or(Error::Resource)?;
        let found = self.letters.binary_search_by_key(&(instance, copy), |item| (item.instance, item.copy));
        let letters = self.letters[found.map_err(|_| Error::Resource)?];
        Ok(ShownLetters {
            lines: letters.lines.slice(&self.lines).ok_or(Error::Index)?,
            offset: letters.offset,
            tint: letters.tint,
        })
    }

    pub fn revision(&self) -> Option<Revision> {
        self.revision
    }
    pub fn forget(&mut self) {
        self.revision = None;
    }
    fn entry(&self, layer: &DisplayLayer) -> Result<Entry, Error> {
        self.revision.ok_or(Error::Resource)?;
        self.entries
            .binary_search_by_key(&layer.instance, |item| item.instance)
            .map(|n| self.entries[n])
            .map_err(|_| Error::Resource)
    }
    pub fn reveal_bands(&self, instance: u32) -> Result<Option<&[Frame]>, Error> {
        self.revision.ok_or(Error::Resource)?;
        let Ok(index) = self.entries.binary_search_by_key(&instance, |item| item.instance) else {
            return Ok(None);
        };
        let Some(range) = self.entries[index].reveal_bands else {
            return Ok(None);
        };
        range.slice(&self.reveal_bands).ok_or(Error::Index).map(Some)
    }
    pub fn layer(&self, layer: &DisplayLayer) -> Result<TextLayer<'_>, Error> {
        let entry = self.entry(layer)?;
        Ok(TextLayer {
            lines: entry.lines.slice(&self.lines).ok_or(Error::Index)?,
            turns: entry.turns.slice(&self.turns).ok_or(Error::Index)?,
            attachments: entry.pictures.slice(&self.pictures).ok_or(Error::Index)?,
            emoji: entry.emoji,
            icons: entry.icons.slice(&self.icons).ok_or(Error::Index)?,
            backgrounds: entry
                .backgrounds
                .slice(&self.backgrounds)
                .ok_or(Error::Index)?,
            spoilers: entry.spoilers.slice(&self.spoilers).ok_or(Error::Index)?,
            quotes: entry.quotes.slice(&self.quotes).ok_or(Error::Index)?,
            clip: entry.clip,
        })
    }
    pub fn lines(&self, layer: &DisplayLayer) -> Result<&[TextLine], Error> {
        self.entry(layer)?.lines.slice(&self.lines).ok_or(Error::Index)
    }
    pub fn clip(&self, layer: &DisplayLayer) -> Result<Option<Frame>, Error> {
        Ok(self.entry(layer)?.clip)
    }
    pub fn backgrounds(&self, layer: &DisplayLayer) -> Result<&[TextBackground], Error> {
        self.entry(layer)?.backgrounds.slice(&self.backgrounds).ok_or(Error::Index)
    }
    pub fn quotes(&self, layer: &DisplayLayer) -> Result<&[QuoteBox], Error> {
        self.entry(layer)?.quotes.slice(&self.quotes).ok_or(Error::Index)
    }
    pub fn spoilers(&self, layer: &DisplayLayer) -> Result<&[Frame], Error> {
        self.entry(layer)?.spoilers.slice(&self.spoilers).ok_or(Error::Index)
    }
    pub fn emoji(&self, layer: &DisplayLayer) -> Result<usize, Error> {
        Ok(self.entry(layer)?.emoji)
    }
    pub fn attachments(&self, layer: &DisplayLayer) -> Result<&[Picture], Error> {
        self.entry(layer)?
            .pictures
            .slice(&self.pictures)
            .ok_or(Error::Index)
    }
    pub fn shift(&self, layer: &DisplayLayer) -> Result<f64, Error> {
        Ok(self.entry(layer)?.shift)
    }
    pub fn parts(&self, layer: &DisplayLayer) -> Result<TextParts<'_>, Error> {
        let entry = self.entry(layer)?;
        let parts = entry.parts.slice(&self.parts).ok_or(Error::Index)?;
        Ok(TextParts { parts, dissolved: entry.dissolved })
    }
    pub fn icons(&self, layer: &DisplayLayer) -> Result<&[IconMark], Error> {
        self.entry(layer)?.icons.slice(&self.icons).ok_or(Error::Index)
    }
}

#[cfg(test)]
mod text_clipping_tests {
    use super::*;

    #[test]
    fn smooth_centering_preserves_the_fractional_block_offset() {
        assert_eq!(block_shift(5., Align::Center, true), 2.5);
        assert_eq!(block_shift(5., Align::Center, false), 3.);
        assert_eq!(block_shift(5., Align::Start, true), 0.);
        assert_eq!(block_shift(5., Align::End, true), 5.);
    }

    #[test]
    fn clip_only_overflow_and_preserve_ink_beyond_the_line_box() {
        let view = Frame { x: 10., y: 20., width: 80., height: 16. };
        let near = Frame { x: 8., y: 17., width: 84., height: 22. };
        assert_eq!(text_clip(view, near, std::iter::empty(), &[]), None);
        let bounds = Frame { height: 32., ..view };
        let cut = text_clip(view, bounds, [(19., 36.), (36., 56.1)].into_iter(), &[]);
        assert_eq!(cut, Some(Frame { x: 8., y: 15., width: 84., height: 26. }));
        let mark = TextBackground {
            frame: Frame { y: 13.5, ..view },
            color: 0xff,
            radius: 2.,
            covers_text: false,
            block: None,
        };
        let cut = text_clip(view, bounds, std::iter::empty(), &[mark]);
        assert_eq!(cut, Some(Frame { x: 8., y: 13., width: 84., height: 30. }));
        assert_eq!(text_clip(Frame::default(), bounds, std::iter::empty(), &[]), Some(Frame::default()));
    }
}


pub fn between_pixels(layout: &crate::runtime::PageLayout, layer: &DisplayLayer, bounds: Frame, scale: f64) -> bool {
    use loom_runtime::layout::tree::Kind;
    let tree = &layout.layout.tree;
    tree.nodes.get(layer.element as usize).is_some_and(|n| n.kind == Kind::Text)
        && crate::clip::fractional_layer(layout, layer.element, bounds, scale)
}

#[cfg(test)]
use crate::clip::off_grid;

#[test]
fn fractional_text_checks_all_four_device_edges() {
    let bounds = Frame { x: 6., y: 3.5, width: 5., height: 17. };
    assert!(off_grid(bounds, 1.));
    assert!(!off_grid(bounds, 2.));
    assert!(off_grid(Frame { width: 5.125, ..bounds }, 2.));
    assert!(off_grid(Frame { height: 17.1, ..bounds }, 2.));
    assert!(!off_grid(Frame { x: 6.004, ..bounds }, 2.));
}

#[test]
fn token_field_origin_keeps_fractional_center() {
    use loom_runtime::layout::tree::Kind;
    assert_eq!(origin_offset(Kind::TokenField as u8, 22., 17.), 2.5);
    assert_eq!(origin_offset(Kind::SearchField as u8, 22., 17.), 2.5);
    assert_eq!(origin_offset(Kind::TextField as u8, 22., 17.), 3.);
}
