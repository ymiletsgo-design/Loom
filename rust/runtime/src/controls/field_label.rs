use super::field_style::FieldStyle;
use crate::builtins::text::{starts_right_to_left, strong_direction};
use crate::display::{Display, DisplayLayer, Op, Rgba};
use crate::layout::{
    box_model::{Insets, Size},
    page::{PageLayout, TextHost, TextItem},
    style::{Align, flag},
    text::LineGrid,
    tree::{Kind, NIL, bit},
};
use crate::model::{Frame, Value};
use crate::session::{EvaluatedProperty, Session};
use crate::values::{Error, Result, Values};

const TEXT: u16 = 0;
const BINDING: u16 = 37;
pub(crate) const LINE_LIMIT: u16 = 27;
const PLACEHOLDER: u16 = 33;
const DISABLED: u16 = 58;
const STEPS: u16 = 65;
pub(crate) const SECURE: u16 = 63;
const PLACEHOLDER_LINES: u16 = 151;
const PREFIX: u16 = 166;
const SUFFIX: u16 = 175;
pub(crate) const SECRET_FIELD: u16 = 241;
pub(crate) const SECRET_TEXT: u16 = 244;

pub(crate) fn mask(text: &str) -> Result<String> {
    dots(loom_strings::characters(text).count())
}

pub(super) fn dots(count: usize) -> Result<String> {
    if count > crate::values::STRING_BYTES / "•".len() {
        return Err(Error::Limit("field mask"));
    }
    Ok("•".repeat(count))
}

pub(crate) fn affix(text: &str, multiple_lines: bool) -> std::borrow::Cow<'_, str> {
    if !multiple_lines && text.contains('\n') {
        text.replace("\r\n", " ").replace('\n', " ").into()
    } else {
        text.into()
    }
}

pub(crate) fn field_prefix<'a>(values: Values<'a>, props: &[EvaluatedProperty], kind: Kind, multiple_lines: bool) -> std::borrow::Cow<'a, str> {
    let prefix = props.iter().rev().find_map(|p| match p.value {
        Value::String(id) if p.key == PREFIX && p.action.is_none() && kind == Kind::TextField => values.string(id).ok(),
        _ => None,
    });
    affix(prefix.unwrap_or(""), multiple_lines)
}

#[derive(Clone, Copy)]
pub struct FieldLines {
    masked: bool,
    kind: Kind,
    multiline: bool,
    placeholder_limit: Option<i64>,
}

fn field_height(text_height: f64) -> f64 {
    (text_height.ceil() + 12.).max(28.)
}

pub(crate) fn measure_field(
    session: &Session<'_>,
    instance: u32,
    props: &[EvaluatedProperty],
    bound: String,
    max_width: f64,
    padding: Insets,
    host: &mut impl TextHost,
) -> Option<Size> {
    let values = session.values();
    let get = |key| {
        props
            .iter()
            .rev()
            .find(|p| p.key == key && p.action.is_none())
            .map(|p| p.value)
    };
    let text = |key| match get(key) {
        Some(Value::String(id)) => values.string(id).unwrap_or_default(),
        _ => "",
    };
    let lines = |key| get(key).and_then(|v| values.integer(v)).unwrap_or(1).max(0);
    let (limit, hint_limit, hint) = (lines(LINE_LIMIT), lines(PLACEHOLDER_LINES), text(PLACEHOLDER));
    let wraps_hint = hint_limit != 1 && !hint.is_empty();
    if limit <= 1 && !wraps_hint {
        return None;
    }
    let width = if max_width.is_finite() {
        max_width
    } else {
        200.
    };
    let inner = (width + padding.horizontal() - padding.leading.max(10.) - 10.).max(1.);
    let mut high = |text: &str, line_limit| {
        let item = TextItem { text, line_limit, instance };
        Some(host.field_prompt(item, inner, session, props)?.size.height)
    };
    let mut height = 0_f64;
    if limit > 1 {
        let secure = values.truth(get(SECURE).unwrap_or(Value::Null)).ok()?;
        let affix = |key| if secure { "" } else { text(key) };
        let mut label = affix(PREFIX).to_owned();
        label.push_str(&if secure { mask(&bound).ok()? } else { bound });
        label.push_str(if label.is_empty() { hint } else { affix(SUFFIX) });
        if label.is_empty() || label.ends_with(LINE_BREAKS) {
            label.push('\u{200b}');
        }
        height = high(&label, limit)?;
    }
    if wraps_hint {
        height = height.max(high(hint, hint_limit)?);
    }
    Some(Size {
        width,
        height: field_height(height),
    })
}

pub(super) const LINE_BREAKS: [char; 7] = [
    '\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
];

impl FieldLines {
    pub fn measured_placeholder(kind: u8, limit: i64) -> Option<Self> {
        (Kind::from_code(kind) == Some(Kind::TextField)).then_some(Self {
            masked: false,
            kind: Kind::TextField,
            multiline: false,
            placeholder_limit: Some(limit),
        })
    }

    pub fn editing(self) -> bool {
        self.multiline && self.placeholder_limit.is_none()
    }

    pub fn opens_line(self, text: &str) -> bool {
        self.editing() && text.ends_with(LINE_BREAKS)
    }

    pub fn paragraph_directions<'a>(
        text: &'a str,
        starts: impl Iterator<Item = u32> + 'a,
    ) -> impl Iterator<Item = bool> + 'a {
        let mut paragraphs = text.split_inclusive(LINE_BREAKS);
        let (mut end, mut rtl) = (0, false);
        starts.map(move |start| {
            while start as usize >= end {
                let Some(paragraph) = paragraphs.next() else {
                    break;
                };
                end += paragraph.len();
                rtl = strong_direction(paragraph).unwrap_or(rtl);
            }
            rtl
        })
    }

    pub fn dots(self, size: f64, weight: f64) -> Option<DotMetrics> {
        let boldness = (weight - 400.) / 300.;
        self.masked.then_some(DotMetrics {
            diameter: size * (0.426 + 0.065 * boldness),
            kern: size * (0.159 + 0.03 * boldness),
            rise: size * 0.3525,
        })
    }

    pub fn single_line(self) -> bool {
        !self.multiline
    }

    pub fn text_field(self) -> bool {
        self.kind == Kind::TextField
    }

    pub fn width(self, available: f64) -> f64 {
        if self.wraps() {
            available.max(1.)
        } else {
            f64::INFINITY
        }
    }

    pub fn wraps(self) -> bool {
        self.multiline || self.placeholder_limit.is_some()
    }

    pub fn limit(self) -> usize {
        match self.placeholder_limit {
            Some(n) if n > 0 => n as usize,
            _ if self.wraps() => usize::MAX,
            _ => 1,
        }
    }

    pub fn grid(ascent: f64, descent: f64) -> LineGrid {
        let baseline = ascent.round();
        LineGrid::field_line(baseline + descent.round(), baseline)
    }

    pub fn top(self, frame: Frame, block_height: f64, descent: f64) -> f64 {
        let rounding = descent.ceil() - descent.round();
        let local = Frame { y: 0., ..frame };
        frame.y
            + super::field_geometry::field_top(
                local,
                block_height,
                rounding,
                self.multiline,
                5.,
                0.,
            )
    }
}

pub struct DotMetrics {
    pub diameter: f64,
    pub kern: f64,
    pub rise: f64,
}

fn field_alignment(stored: Align, natural: bool, rtl: bool, multiline: bool) -> Align {
    let resolved = match stored {
        Align::Start if rtl && !natural => Align::End,
        Align::End if rtl && !natural => Align::Start,
        align => align,
    };
    if multiline || rtl && resolved == Align::End {
        resolved
    } else {
        Align::Start
    }
}

#[test]
fn field_direction_flips_explicit_edges_before_placing_the_caret() {
    assert_eq!(
        field_alignment(Align::Start, false, true, false),
        Align::End
    );
    assert_eq!(
        field_alignment(Align::End, false, true, false),
        Align::Start
    );
    assert_eq!(
        field_alignment(Align::Start, true, true, false),
        Align::Start
    );
    assert_eq!(field_alignment(Align::End, true, true, false), Align::End);
    assert_eq!(
        field_alignment(Align::End, false, false, false),
        Align::Start
    );
    assert_eq!(field_alignment(Align::End, false, false, true), Align::End);
    assert_eq!(
        field_alignment(Align::Center, false, true, true),
        Align::Center
    );
}

pub struct FieldLabel {
    pub lines: Option<FieldLines>,
    pub text: String,
    pub frame: Frame,
    pub color: Rgba,
    pub suffix: Option<(usize, Rgba)>,
    pub align: Align,
}

impl FieldLabel {
    fn clip(&self) -> Frame {
        if !self.lines.is_some_and(|lines| lines.multiline) {
            return self.frame;
        }
        let inset = 5_f64.min(self.frame.height / 2.);
        Frame {
            y: self.frame.y + inset,
            height: self.frame.height - 2. * inset,
            ..self.frame
        }
    }

    pub fn read(
        layout: &PageLayout,
        session: &Session<'_>,
        layer: &DisplayLayer,
    ) -> Result<Option<Self>> {
        let node = layout
            .layout
            .tree
            .nodes
            .get(layer.element as usize)
            .ok_or(Error::InvalidReference)?;
        let search = node.kind == Kind::SearchField;
        let token = node.kind == Kind::TokenField;
        let plain = node.kind == Kind::TextField;
        if !search && !token && !plain {
            return Ok(None);
        }
        let instance = session
            .instances()
            .get(layer.instance as usize)
            .ok_or(Error::InvalidReference)?;
        if layout.element(layer.instance as usize) != Some(layer.element) {
            return Err(Error::InvalidReference);
        }
        let props = instance
            .properties
            .slice(session.properties())
            .ok_or(Error::InvalidReference)?;
        let values = session.values();
        let get = |key| {
            props
                .iter()
                .rev()
                .find(|p| p.key == key && p.action.is_none())
                .map_or(Value::Null, |p| p.value)
        };
        let populated = token && super::tokens::read(values, get(STEPS))?.len() != 0;
        let host_field = match get(SECRET_FIELD) {
            Value::String(id) => !values.string(id)?.is_empty(),
            Value::Null | Value::Bool(false) => false,
            _ => return Ok(None),
        };
        let secure = values.truth(get(SECURE))?;
        if values.truth(get(SECRET_TEXT))? {
            return Ok(None);
        }
        let text = |key| match get(key) {
            Value::String(id) => values.string(id),
            _ => Ok(""),
        };
        let active = layout.active_field(layer.instance);
        let bound = if host_field {
            String::new()
        } else if let Some(active) = active {
            let shown = active.edit.text();
            if secure { mask(shown)? } else { shown.to_owned() }
        } else if secure {
            let value = props
                .iter()
                .rev()
                .find(|p| matches!(p.key, TEXT | BINDING) && p.action.is_none())
                .map_or(Value::Null, |p| p.value);
            match value {
                Value::Null => String::new(),
                Value::String(id) => mask(values.string(id)?)?,
                _ => return Ok(None),
            }
        } else {
            layout.content(session, layer.instance)?.0
        };
        let limit = values.integer(get(LINE_LIMIT)).unwrap_or(1);
        let affixes = plain && !host_field && !secure;
        let prefix = affix(if affixes { text(PREFIX)? } else { "" }, limit > 1);
        let hint = !populated && prefix.is_empty() && bound.is_empty();
        let mut suffix = None;
        let mut label = if hint {
            text(PLACEHOLDER)?.to_owned()
        } else {
            let mut label = prefix.into_owned();
            label.push_str(&bound);
            if affixes {
                let tail = affix(text(SUFFIX)?, limit > 1);
                suffix = (!tail.is_empty()).then_some(label.len());
                label.push_str(&tail);
            }
            label
        };
        if label.is_empty() {
            if !search && !populated && active.is_none() {
                return Ok(None);
            }
            label.push('\u{200b}');
        }
        let paint = layout.paint(layer.element);
        let rtl = layout.layout.tree.n(layer.element).has(bit::RTL);
        let padding = layout.layout.tree.style(layer.element).padding;
        let style = FieldStyle {
            kind: node.kind,
            rtl,
            align: paint.align,
            line_limit: limit,
            placeholder_lines: values.integer(get(PLACEHOLDER_LINES)).unwrap_or(1),
            has_placeholder: hint,
            leading_padding: padding.leading,
        };
        let mut area = style.plain_area(
            Size {
                width: layer.frame.width,
                height: layer.frame.height,
            },
            layout.fields,
        );
        let follows_text = plain && !hint && limit <= 1 && layout.fields.aligns_by_writing_direction;
        let mut align = if token && rtl {
            Align::End
        } else if !follows_text {
            field_alignment(paint.align, paint.natural, rtl, limit > 1)
        } else if active.map_or_else(
            || starts_right_to_left(&bound),
            |field| {
                field.edit.marked().is_none_or(|marked| marked.start != 0)
                    && starts_right_to_left(field.edit.committed_text())
            },
        ) {
            Align::End
        } else {
            Align::Start
        };
        if populated {
            area = Frame {
                width: layer.frame.width,
                height: layer.frame.height,
                ..Default::default()
            };
        } else if token {
            area = super::tokens::empty_input(
                layer.frame.width,
                padding.leading,
                padding.trailing,
                padding.top,
                rtl,
            );
        }
        if search {
            let bare = layout
                .layout
                .tree
                .style(layer.element)
                .has(flag::BARE_SEARCH);
            if bare && hint {
                return Ok(None);
            }
            let frames = super::search::Layout {
                size: super::Point {
                    x: layer.frame.width,
                    y: layer.frame.height,
                },
                clear_size: super::Point { x: 16., y: 16. },
                left: !hint,
                bare_insets: bare.then_some((padding.leading, padding.trailing)),
                ..Default::default()
            };
            (area, align) = frames.label_area(hint, rtl);
        }
        let mut color = if hint {
            layout.theme.color(paint.tint, "secondary")
        } else {
            let mut foreground = paint.foreground;
            let mut parent = node.parent;
            while foreground.is_none() && parent != NIL {
                foreground = layout.paint(parent).foreground;
                parent = layout.layout.tree.n(parent).parent;
            }
            layout.theme.color(foreground, "text")
        };
        if plain && !hint && values.truth(get(DISABLED))? {
            color[3] *= 0.5;
        }
        Ok(Some(Self {
            lines: Some(FieldLines {
                masked: secure && !hint,
                kind: node.kind,
                multiline: plain && limit > 1,
                placeholder_limit: if plain && hint && style.placeholder_lines != 1 {
                    Some(style.placeholder_lines)
                } else if plain && hint && limit > 1 {
                    Some(limit)
                } else {
                    None
                },
            }),
            text: label,
            color,
            suffix: suffix.map(|at| (at, layout.theme.color(paint.tint, "secondary"))),
            frame: Frame {
                x: layer.frame.x + area.x,
                y: layer.frame.y + area.y,
                ..area
            },
            align,
        }))
    }
}

impl Display {
    pub(crate) fn discard_field_labels(&mut self, mut kind: impl FnMut(u32) -> Option<Kind>) {
        let mut start = 0;
        let mut write = 0;
        for i in 0..self.layers.len() {
            let end = self
                .layers
                .get(i + 1)
                .map_or(self.ops.len(), |next| next.ops as usize);
            let layer = &mut self.layers[i];
            let label = start < end
                && matches!(self.ops[end - 1], Op::Text { .. })
                && matches!(
                    kind(layer.element),
                    Some(Kind::TextField | Kind::SearchField | Kind::TokenField)
                );
            let keep = end - usize::from(label);
            if write != start {
                self.ops.copy_within(start..keep, write);
            }
            layer.ops = write as u32;
            write += keep - start;
            start = end;
        }
        self.ops.truncate(write);
    }

    pub fn append_field_labels(
        &mut self,
        layout: &PageLayout,
        session: &Session<'_>,
    ) -> Result<()> {
        if !self.is_complete() {
            return Err(Error::Limit("display layers"));
        }
        let mut end = self.ops.len();
        for layer in self.layers.iter().rev() {
            let start = layer.ops as usize;
            if start > end {
                return Err(Error::InvalidReference);
            }
            end = start;
        }
        if end != 0 {
            return Err(Error::InvalidReference);
        }
        let mut additions = Vec::new();
        for (i, layer) in self.layers.iter().enumerate() {
            if layer.opacity > 0.
                && !self.ops(i).iter().any(|op| matches!(op, Op::Text { .. }))
                && let Some(label) = FieldLabel::read(layout, session, layer)?
            {
                additions.push((
                    i,
                    Op::Text {
                        frame: label.clip(),
                        color: label.color,
                        align: label.align,
                    },
                ));
            }
        }
        if additions.is_empty() {
            return Ok(());
        }
        let count = self
            .ops
            .len()
            .checked_add(additions.len())
            .ok_or(Error::Limit("field ops"))?;
        u32::try_from(count).map_err(|_| Error::Limit("field ops"))?;
        let mut write = count;
        let mut end = self.ops.len();
        self.ops.resize(count, additions[0].1);
        for (i, layer) in self.layers.iter_mut().enumerate().rev() {
            if additions.last().is_some_and(|(at, _)| *at == i) {
                write -= 1;
                self.ops[write] = additions.pop().unwrap().1;
            }
            let start = layer.ops as usize;
            write -= end - start;
            self.ops.copy_within(start..end, write);
            layer.ops = write as u32;
            end = start;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recycled_layers_keep_ordinary_text_and_rebuild_only_the_field_labels() {
        let mut display = Display::default();
        let frame = Frame::default();
        let label = Op::Text {
            frame,
            color: [1.; 4],
            align: Align::Center,
        };
        let fill = Op::Fill {
            frame,
            color: [0.; 4],
            radius: 4.,
            ellipse: false,
        };
        for (element, ops) in [0, 2, 2, 3, 4].into_iter().enumerate() {
            display.layers.push(DisplayLayer {
                element: element as u32,
                instance: element as u32,
                frame,
                clip: frame,
                opacity: 1.,
                ops,
            });
        }
        display.ops.extend([fill, label, label, label, fill, label]);
        let kinds = [
            Kind::SearchField,
            Kind::TextField,
            Kind::Text,
            Kind::TokenField,
            Kind::TextField,
        ];
        display.discard_field_labels(|e| Some(kinds[e as usize]));
        assert_eq!(display.ops, [fill, label, fill]);
        assert_eq!(display.ops(0), [fill]);
        assert!(display.ops(1).is_empty());
        assert_eq!(display.ops(2), [label]);
        assert!(display.ops(3).is_empty());
        assert_eq!(display.ops(4), [fill]);
    }

    #[test]
    fn wrapped_lines_and_neutral_paragraphs_inherit_the_first_strong_letter() {
        let text = "ABC שלום\nשלום world\n123\n\u{2067}שלום\u{2069}English";
        let starts = [0, 4, 13, 22, 28, 32];
        let directions: Vec<_> =
            FieldLines::paragraph_directions(text, starts.into_iter()).collect();
        assert_eq!(directions, [false, false, true, true, true, false]);
    }

    #[test]
    fn masks_expose_only_one_dot_per_character() {
        assert_eq!(mask("").unwrap(), "");
        assert_eq!(mask("x\r\ny").unwrap(), "•••");
        assert_eq!(mask("a\u{301}👨‍👩‍👧字").unwrap(), "•••");
        assert_eq!(mask("น้ำใจ").unwrap(), "•••");
    }

    #[test]
    fn only_wrapped_labels_break_at_the_available_width() {
        let mut lines = FieldLines {
            masked: false,
            kind: Kind::SearchField,
            multiline: false,
            placeholder_limit: None,
        };
        assert_eq!(lines.width(176.), f64::INFINITY);
        lines.kind = Kind::TextField;
        assert_eq!(lines.width(176.), f64::INFINITY);
        lines.placeholder_limit = Some(2);
        assert_eq!(lines.width(176.), 176.);
        lines.placeholder_limit = None;
        lines.multiline = true;
        assert_eq!(lines.width(0.), 1.);
        assert!(lines.opens_line("a\n") && !lines.opens_line("a\nb"));
        lines.multiline = false;
        assert!(!lines.opens_line("a\n"));
    }

    #[test]
    fn field_height_counts_whole_lines() {
        assert_eq!(
            [1., 2., 3., 4.].map(|n| field_height(n * 16.)),
            [28., 44., 60., 76.]
        );
        assert_eq!(field_height(13.), 28.);
        assert_eq!(field_height(32.25), 45.);
        let lines = FieldLines::measured_placeholder(Kind::TextField as u8, 0).unwrap();
        assert_eq!(lines.limit(), usize::MAX);
        assert!(FieldLines::measured_placeholder(Kind::Text as u8, 2).is_none());
    }

    #[test]
    fn field_lines_round_baseline_and_descent_individually() {
        let grid = FieldLines::grid(14.502, 3.164);
        assert_eq!(grid.baseline(0), 15.);
        assert_eq!(grid.advance(), 18.);
        let frame = Frame {
            y: 30.,
            height: 28.,
            ..Default::default()
        };
        let mut lines = FieldLines {
            masked: false,
            kind: Kind::TextField,
            multiline: false,
            placeholder_limit: None,
        };
        assert_eq!(lines.top(frame, grid.advance(), 3.164), 34.5);
        assert_eq!(lines.limit(), 1);
        lines.multiline = true;
        assert_eq!(lines.top(frame, grid.advance() * 2., 3.164), 35.);
        assert_eq!(lines.limit(), usize::MAX);
        lines.placeholder_limit = Some(2);
        assert_eq!(lines.limit(), 2);
    }
}
