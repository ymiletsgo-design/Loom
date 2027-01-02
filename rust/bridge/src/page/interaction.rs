use super::{Measurements, PageHandle, commands::{control, sign, typing}, find, frame, input::*, library, program::Asked, surface};
use loom_runtime::{
    layout::page::PageLayout,
    page::{SceneEvent, Surface},
    controls::{
        input_keys::{System, code},
        native_scroll::{self, Clock, Wheel},
        field_drag::FieldRoom,
        field_window::FieldWindow,
        key_entry::Action,
        typing::{Caret, Found, Keeper, Press, Report, Rows, Segmented, Typed},
        Point,
        actions::Tap,
        batch::{Change, Input as Control, Pinch, TimedInput},
        keyboard::SHIFT,
        shown_text,
        wheel::Phase,
    },
    display::Sign,
    model::Frame,
    session::{Event, Input},
};
use loom_motion::{Phase as GesturePhase, ScrollEvent};
use std::sync::OnceLock;

pub(super) const SYSTEM: System = if cfg!(windows) { System::Windows } else if cfg!(target_os = "macos") { System::Mac } else { System::Linux };

pub(super) fn scalar(value: Input<'_>) -> Option<f64> {
    let n = number(value)?;
    n.is_finite().then_some(n)
}

pub(super) fn point(x: Input<'_>, y: Input<'_>) -> Option<Point> {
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

pub struct FieldRows<'a> {
    pub layout: &'a PageLayout,
    pub other: Option<(loom_runtime::identity::InstanceId, &'a str)>,
}

#[derive(Clone, Copy)]
pub struct TypingHost {
    pub clusters: fn(&str) -> Vec<usize>,
    pub rows: fn(FieldRows) -> Rows,
    pub speech: fn(&PageLayout, loom_runtime::identity::InstanceId, &loom_runtime::access::SpokenField<'_>) -> Option<loom_runtime::controls::field_speech::FieldSpeech>,
    pub spot: fn(&PageLayout, Point, bool) -> Option<Caret>,
    pub room: fn(&PageLayout) -> Option<FieldRoom>,
}

pub(super) static TYPING: OnceLock<TypingHost> = OnceLock::new();
static WORDS: OnceLock<fn(&str) -> Vec<usize>> = OnceLock::new();

pub fn set_typing_host(host: TypingHost) {
    let _ = TYPING.set(host);
}

pub fn set_dictionary(words: fn(&str) -> Vec<usize>) {
    let _ = WORDS.set(words);
}

pub(crate) fn dictionary(text: &str) -> Vec<usize> {
    WORDS.get().map_or_else(Vec::new, |words| words(text))
}

fn character_ends(text: &str) -> Vec<usize> {
    loom_strings::characters(text).scan(0, |end, character| {
        *end += character.len();
        Some(*end)
    }).collect()
}

pub(crate) fn field_rules(host: Option<&TypingHost>) -> Segmented {
    Segmented { clusters: host.map_or(character_ends, |host| host.clusters), words: dictionary }
}

pub(crate) fn shown_word(text: &str, at: usize, utf16: bool) -> Option<std::ops::Range<usize>> {
    shown_text::dictionary_word(text, at, utf16, dictionary)
}

pub(super) fn field_room(page: &loom_runtime::page::Page<'_>) -> Option<FieldRoom> {
    page.field_window().map(FieldWindow::room).or_else(|| TYPING.get().and_then(|host| (host.room)(page.snapshot().ok()?.layout)))
}

fn own_host(page: &loom_runtime::page::Page<'_>) -> Option<&'static TypingHost> {
    TYPING.get().filter(|_| page.field_window().is_none())
}

/// Set by a host that asks the document's `fieldKey` and `paste` handlers itself, as the desktop host does.
const DOCUMENT_ASKED: u32 = 1 << 30;
static FOCUS_CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What the menu is about: a field of this page or of a page it hosts, or text that is shown.
enum MenuTarget {
    Field(Option<loom_runtime::identity::InstanceId>),
    Hosted(u64, Option<loom_runtime::identity::InstanceId>),
    Text { link: bool },
}

struct EditMenuRequest {
    target: MenuTarget,
    at: Point,
    correction: Option<loom_runtime::controls::edit_menu::Correction>,
    /// The guesses of the word are still looked for: nothing of the menu works yet.
    waits: bool,
}

impl EditMenuRequest {
    /// `[target, x, y, [word, from, to, guesses] or null]`, the target being a
    /// field or null, `[page, field or null]` of a hosted page, or whether shown text is a link.
    fn read(values: &[Input<'_>]) -> Option<Self> {
        let &[target, x, y, correction] = values else { return None };
        let field = |value: Input<'_>| match value {
            Input::Null => Some(None),
            Input::Int(id) => Some(Some(loom_runtime::identity::InstanceId(id as u64))),
            _ => None,
        };
        let target = match target {
            Input::Bool(link) => MenuTarget::Text { link },
            Input::List(_) => {
                let &[Input::Int(page), hosted] = list(target)? else { return None };
                MenuTarget::Hosted(page as u64, field(hosted)?)
            }
            _ => MenuTarget::Field(field(target)?),
        };
        let mut waits = false;
        let correction = match correction {
            Input::Null => None,
            _ => {
                let &[Input::Text(word), from, to, guesses] = list(correction)? else { return None };
                waits = matches!(guesses, Input::Null);
                let guesses = if waits { Vec::new() } else {
                    list(guesses)?.iter().map(|&value| match value { Input::Text(text) => Some(text.to_owned()), _ => None }).collect::<Option<Vec<_>>>()?
                };
                Some(loom_runtime::controls::edit_menu::Correction { range: integer::<usize>(from)?..integer::<usize>(to)?, word: word.to_owned(), guesses })
            }
        };
        Some(Self { target, at: point(x, y)?, correction, waits })
    }

    fn open(self, id: u64, live: &mut super::LivePage) -> Option<()> {
        let (mut tokens, mut hosted_field) = (None, None);
        let mut offer = match self.target {
            MenuTarget::Text { link } => live.page.copy_offer(link),
            MenuTarget::Field(field) => {
                hosted_field = live.page.menu_field(field).map(|found| (None, Some(found)));
                live.page.field_offer(field, self.correction).ok()?
            }
            MenuTarget::Hosted(page, field) => {
                let hosted = (page != id).then(|| find::<PageHandle>(page)).flatten()?;
                let mut guard = hosted.try_lock().ok()?;
                let hosted = guard.as_mut()?;
                tokens = Some(hosted.page.menu_tokens());
                hosted_field = Some((Some(page), hosted.page.menu_field(field)));
                hosted.page.field_offer(field, self.correction).ok()?
            }
        };
        if self.waits {
            offer.commands.iter_mut().for_each(|offered| offered.enabled = false);
        }
        live.page.show_measured_edit_menu(self.at, offer, &mut live.metrics).ok()?;
        if let Some(tokens) = tokens {
            live.page.edit_menus().wear(tokens);
        }
        if let Some((hosted, field)) = hosted_field {
            live.page.edit_menus().bind(hosted, field);
        }
        Some(())
    }
}

/// Keeps the open menu with its field: it closes when the field is gone or has turned secret, and it wears
/// the colours of the hosted page that holds the field. A busy hosted page leaves it as it is.
pub(super) fn follow_edit_menu(live: &mut super::LivePage) {
    if !live.page.edit_menu_holds_input() {
        return;
    }
    let Some((hosted, field)) = live.page.edit_menus().open().map(|menu| (menu.hosted, menu.field)) else { return };
    let Some(hosted) = hosted else {
        if field.is_some_and(|field| live.page.lost_menu_field(field)) {
            live.page.close_edit_menu();
        }
        return;
    };
    let Some(handle) = find::<PageHandle>(hosted) else { return live.page.close_edit_menu() };
    let Ok(mut guard) = handle.try_lock() else { return };
    let Some(child) = guard.as_mut() else { return live.page.close_edit_menu() };
    if field.is_some_and(|field| child.page.lost_menu_field(field)) {
        live.page.close_edit_menu();
    } else {
        live.page.edit_menus().wear(child.page.menu_tokens());
    }
}

/// The rows of the open edit menu, nothing when none is open: each a title, its rectangle, whether it works and
/// whether it is the one the keys are on.
fn edit_menu_rows(page: &mut loom_runtime::page::Page<'_>) -> Option<Vec<u8>> {
    let mut w = frame::Writer(Vec::new());
    let Some(menu) = page.edit_menus().open() else { return Some(w.0) };
    w.count(menu.rows.len())?;
    for (index, row) in menu.rows.iter().enumerate() {
        w.string(&row.title)?;
        w.floats(&[row.frame.x, row.frame.y, row.frame.width, row.frame.height])?;
        w.byte(row.enabled.into())?;
        w.byte((menu.selected == Some(index)).into())?;
    }
    Some(w.0)
}

/// An answer that follows a chosen command of the edit menu starts with `LPM1`, the command and, for spelling,
/// the word it corrects; the answer as usual comes after it.
fn chosen(page: &mut loom_runtime::page::Page<'_>, answer: Vec<u8>) -> Option<Vec<u8>> {
    use loom_runtime::controls::edit_menu::EditCommand;
    let Some(choice) = page.take_edit_choice() else { return Some(answer) };
    let (code, guess) = match &choice.command {
        EditCommand::Undo => (0, ""),
        EditCommand::Redo => (1, ""),
        EditCommand::Cut => (2, ""),
        EditCommand::Copy => (3, ""),
        EditCommand::Paste => (4, ""),
        EditCommand::Delete => (5, ""),
        EditCommand::SelectAll => (6, ""),
        EditCommand::CopyLink => (7, ""),
        EditCommand::Guess(word) => (8, word.as_str()),
        EditCommand::NoGuesses => (9, ""),
        EditCommand::IgnoreSpelling => (10, ""),
        EditCommand::LearnSpelling => (11, ""),
    };
    let mut w = frame::Writer(b"LPM1".to_vec());
    w.byte(code)?;
    w.string(guess)?;
    w.byte(u8::from(choice.correction.is_some()))?;
    if let Some(correction) = &choice.correction {
        w.string(&correction.word)?;
        w.count(correction.range.start)?;
        w.count(correction.range.end)?;
    }
    w.put(&answer)?;
    Some(w.0)
}

fn typed(v: Input<'_>) -> Option<Typed<'_>> {
    Some(match list(v)? {
        &[Input::Int(typing::KEY), Input::Text(""), Input::Text(command), Input::Int(0)] if command.ends_with(':') => {
            use loom_runtime::controls::keyboard::COMMAND;
            let code = match command {
                "cancelOperation:" => 53,
                "insertNewline:" | "insertLineBreak:" => 36,
                _ => u16::MAX,
            };
            let flags = match command {
                "copy:" | "cut:" => COMMAND,
                "insertLineBreak:" => SHIFT,
                _ => 0,
            };
            Typed::Key { code, letter: Some(command), flags }
        }
        &[Input::Int(typing::KEY), key, letter, flags] => Typed::Key {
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
        &[Input::Int(typing::TEXT), Input::Text(text)] => Typed::Text(text),
        &[Input::Int(typing::PASTE), Input::Text(text)] => Typed::Paste(text),
        &[Input::Int(typing::PASTE), Input::Text(text), x, y] => Typed::Land { point: point(x, y)?, offset: None, text },
        &[Input::Int(typing::MARKED), Input::Text(text), start, end] => Typed::Marked {
            text,
            start: integer(start)?,
            end: integer(end)?,
        },
        &[Input::Int(typing::TEXT), Input::Text(text), from, to] => Typed::Replace {
            range: [integer(from)?, integer(to)?], text, marked: None,
        },
        &[Input::Int(typing::MARKED), Input::Text(text), from, to, start, end] => Typed::Replace {
            range: [integer(from)?, integer(to)?], text, marked: Some([integer(start)?, integer(end)?]),
        },
        &[Input::Int(typing::SELECT), start, end] => Typed::Select([integer(start)?, integer(end)?]),
        &[Input::Int(typing::UNMARK)] => Typed::Unmark,
        &[Input::Int(typing::FOCUS), target, Input::Int(found)] => {
            use loom_runtime::{controls::typing::InputTarget, identity::InstanceId};
            let target = match target {
                Input::Text(name) => InputTarget::Name(name),
                Input::Int(id) => InputTarget::Mounted(InstanceId(id as u64)),
                _ => return None,
            };
            Typed::Find(target, match found {
                0 => Found::Caret,
                1 => Found::All,
                2 => Found::EmptyCell,
                _ => return None,
            })
        }
        &[Input::Int(typing::FOCUS), place] => Typed::Focus(integer(place), None),
        &[Input::Int(typing::FOCUS), place, x, y, Input::Int(clicks), Input::Bool(extends)] => {
            Typed::Focus(integer(place), Some(Press { point: point(x, y)?, clicks, extends }))
        }
        &[Input::Int(typing::DRAG), x, y, Input::Bool(extends)] => Typed::Drag(Press { point: point(x, y)?, clicks: 1, extends }),
        _ => return None,
    })
}

fn track_editor(live: &mut super::LivePage) {
    let focus = live.page.focused_identity();
    if live.editing.0 != focus {
        live.editing = (focus, live.editing.1.wrapping_add(1));
    }
}

pub(super) fn active_editor(live: &mut super::LivePage) -> Option<loom_runtime::identity::InstanceId> {
    let id = live.editing.0?;
    if live.page.focused_identity()? != id { return None }
    if live.page.entry_frame().is_some() || live.page.time_frame().is_some() || live.page.code_caret(None).is_some() {
        return Some(id);
    }
    live.page.follow_field_text(&field_rules(TYPING.get())).ok()?;
    live.page.field_edit().map(|_| id)
}

fn owns_edit(id: u64, live: &mut super::LivePage, handle: Input<'_>) -> bool {
    let Some(&[Input::Int(page), Input::Int(identity), Input::Int(lease)]) = list(handle) else { return false };
    let field = Some(loom_runtime::identity::InstanceId(identity as u64));
    page as u64 == id && live.editing == (field, lease as u64) && live.page.focused_identity() == field
}

pub(super) struct OutgoingText {
    field: loom_runtime::identity::InstanceId,
    units: std::ops::Range<usize>,
    text: std::sync::Arc<str>,
    bytes: std::ops::Range<usize>,
}

impl OutgoingText {
    fn removal(self, live: &mut super::LivePage) -> Option<std::ops::Range<usize>> {
        if active_editor(live)? != self.field || live.page.types_private() { return None }
        let edit = live.page.field_edit()?;
        if self.units.start > edit.length() { return None }
        let current = edit.text().get(edit.byte(self.units.start)..edit.byte(self.units.end.min(edit.length())))?;
        loom_strings::equal(current, self.text.get(self.bytes)?).then_some(self.units)
    }
}

pub(super) fn editing(id: u64, live: &mut super::LivePage, args: &[Input<'_>], reason: &mut super::Reason) -> Option<Vec<u8>> {
    let question = match *args {
        [handle @ Input::List(_), ref question @ ..] => {
            if !owns_edit(id, live, handle) {
                *reason = super::Reason::Stale;
                return None;
            }
            question
        }
        [Input::Null, ref question @ ..] => {
            match question {
                [Input::Text("bounds" | "paste")] | [Input::Text("substring"), Input::Int(_), Input::Int(_)]
                | [Input::Int(_), Input::Int(_)] | [Input::Double(_), Input::Double(_), Input::Null] => {}
                [Input::Text(command)] if command.ends_with(':') => {}
                _ => return None,
            }
            active_editor(live)?;
            question
        }
        [Input::Text("drag"), Input::Text("remove")] => {
            let range = live.outgoing_text.take()?.removal(live)?;
            let mut w = frame::Writer(Vec::with_capacity(8));
            w.count(range.start)?;
            w.count(range.len())?;
            return Some(w.0)
        }
        [Input::Text("drag"), Input::Null] => {
            let field = active_editor(live)?;
            if live.page.types_private() { return None }
            live.page.offered_drag()?;
            let edit = live.page.field_edit()?;
            let units = edit.selection();
            if units.is_empty() { return None }
            let bytes = edit.byte(units.start)..edit.byte(units.end);
            let mut w = frame::Writer(Vec::with_capacity(12 + bytes.len()));
            w.count(units.start)?;
            w.count(units.len())?;
            w.string(edit.text().get(bytes.clone())?)?;
            live.outgoing_text = Some(OutgoingText { field, units, text: edit.shared_text(), bytes });
            return Some(w.0)
        }
        [Input::Text("editMenu")] => return edit_menu_rows(&mut live.page),
        [Input::Text("state")] => {
            if live.editing.0.is_none() || live.page.focused_identity() != live.editing.0 { return Some(Vec::new()) }
            return field_reply(live, args, Vec::with_capacity(20))
        }
        [] | [Input::Text("drag")] => {
            if live.editing.0.is_none() || live.page.focused_identity() != live.editing.0 { return Some(Vec::new()) }
            let mut header = Vec::with_capacity(128);
            header.extend_from_slice(&live.editing.1.to_le_bytes());
            header.extend_from_slice(&[0; 4]);
            let Some(mut data) = field_reply(live, args, header) else {
                if live.page.field_edit().is_some() {
                    *reason = super::Reason::Unavailable;
                    return None;
                }
                return Some(Vec::new());
            };
            let length = u32::try_from(data.len() - 8 - args.len()).ok()?;
            data[8..12].copy_from_slice(&length.to_le_bytes());
            return Some(data)
        }
        _ => return None,
    };
    if !question.is_empty() && live.display_link && let Some(answer) = super::code::asked(live, question) {
        return Some(answer);
    }
    match *question {
        [Input::Text("substring"), start, end] if !live.page.types_private() => {
            let edit = live.page.field_edit()?;
            let (start, end): (usize, usize) = (integer(start)?, integer(end)?);
            if end < start || start > edit.length() { return None }
            let (from, to) = (edit.snapped(start), edit.snapped(end.min(edit.length())));
            let mut w = frame::Writer(Vec::new());
            w.count(from)?;
            w.count(to - from)?;
            w.string(edit.text().get(edit.byte(from)..edit.byte(to))?)?;
            Some(w.0)
        }
        [Input::Text("paste")] => {
            let mut w = frame::Writer(Vec::new());
            if let Some((id, secret)) = live.page.paste_target().ok()? {
                w.string(id)?;
                w.byte(u8::from(secret))?;
            }
            Some(w.0)
        }
        [Input::Text(command)] if command.ends_with(':') => {
            let allowed = if let Some(allowed) = live.page.entry_allows(command, &field_rules(TYPING.get())).ok()? {
                allowed
            } else if let Some(index) = ["undo:", "redo:", "cut:", "copy:", "paste:", "delete:", "selectAll:"].iter().position(|&name| name == command) {
                live.page.offered_edits().ok()??[index]
            } else {
                live.page.offers_writing(command).ok()??
            };
            Some(vec![allowed.into()])
        }
        [Input::Text("menu")] => Some(live.page.offered_edits().ok()??.map(u8::from).to_vec()),
        [Input::Text("owner")] => Some(live.editing.0?.0.to_le_bytes().to_vec()),
        [Input::Text("bounds")] => editor_bounds(live),
        [Input::Int(_), Input::Int(_)] if matches!(args.first(), Some(Input::Null)) => {
            field_reply(live, question, Vec::new()).or_else(|| {
                if live.display_link && let Some(bounds) = super::code::asked(live, &[Input::Text("bounds")]) {
                    return Some(bounds);
                }
                editor_bounds(live)
            })
        }
        _ => field_reply(live, question, Vec::new()),
    }
}

fn editor_bounds(live: &mut super::LivePage) -> Option<Vec<u8>> {
    let at = live.page.snapshot().ok()?.layout.mounted_instance(live.editing.0?)?;
    let mut w = frame::Writer(Vec::with_capacity(32));
    if let Some(Frame { x, y, width, height }) = live.page.visible_frame(at, None, Some(0.)).ok()? {
        w.floats(&[x, y, width, height])?;
    }
    Some(w.0)
}

pub(super) fn seen_units(live: &super::LivePage) -> Option<std::ops::Range<usize>> {
    const MARGIN: usize = 2;
    if live.page.types_private() { return None }
    let length = live.page.field_edit()?.length();
    if length == 0 { return Some(0..0) }
    let Some(host) = TYPING.get() else { return Some(0..length) };
    let Rows { rows, area } = (host.rows)(FieldRows { layout: live.page.snapshot().ok()?.layout, other: None });
    let is_seen = |row: &loom_runtime::controls::typing::Row| row.y + row.height > area.y && row.y < area.y + area.height;
    let Some(first) = rows.iter().position(is_seen) else { return Some(0..length) };
    let last = rows.iter().rposition(is_seen)?;
    let end = if last + MARGIN + 1 >= rows.len() { length } else { rows[last + MARGIN].units.end };
    Some(if first <= MARGIN { 0 } else { rows[first - MARGIN].units.start }..end)
}

fn field(live: &mut super::LivePage, question: &[Input<'_>]) -> Option<Vec<u8>> {
    field_reply(live, question, b"LPU1".to_vec())
}

pub(super) fn mark_field(live: &mut super::LivePage) -> Option<()> {
    use loom_runtime::layout::page::MarkedText;
    let shown = mac_field(live);
    live.page.show_field_window(shown.as_ref().and_then(|(_, window)| window.clone()));
    let rows = shown?.0;
    let identity = live.page.focused_identity()?;
    let instance = live.page.snapshot().ok()?.layout.mounted_instance(identity)?;
    let origin = live.page.visible_frame(instance, None, Some(0.)).ok()??;
    let edit = live.page.field_edit()?;
    let selection = edit.selection();
    let mut rects = Vec::new();
    let mut put = |mut frame: Frame, underline: bool| {
        if frame.height <= 0. { return }
        frame.x -= origin.x;
        frame.y -= origin.y;
        if underline {
            frame.y += frame.height - 1.;
            frame.height = 1.;
        }
        rects.push(frame);
    };
    if selection.is_empty() {
        put(rows.frame(selection.clone(), edit.upstream), false);
    }
    for (range, underline) in [(Some(selection.clone()), false), (edit.marked(), true)] {
        let Some(range) = range.filter(|r| !r.is_empty()) else { continue };
        for row in &rows.rows {
            let part = range.start.max(row.units.start)..range.end.min(row.units.end);
            if !part.is_empty() { put(rows.frame(part, false), underline); }
        }
    }
    let mark = MarkedText { from: selection.start as u32, to: selection.end as u32, color: 0, stamp: 0 };
    live.page.mark_text(Some((identity, mark)), rects);
    Some(())
}

pub(super) fn mac_rows(live: &mut super::LivePage) -> Option<Rows> {
    mac_field(live).map(|(rows, _)| rows)
}

fn mac_field(live: &mut super::LivePage) -> Option<(Rows, Option<FieldWindow>)> {
    use loom_runtime::controls::field_label::FieldLabel;
    use loom_runtime::display::DisplayLayer;
    if !live.display_link || live.page.code_caret(None).is_some() { return None }
    let focused = live.page.focused_identity()?;
    let instance = live.page.snapshot().ok()?.layout.mounted_instance(focused)?;
    let frame = live.page.visible_frame(instance, None, Some(0.)).ok()??;
    let snap = live.page.snapshot().ok()?;
    let element = snap.layout.element(instance as usize)?;
    let layer = DisplayLayer { instance, element, frame, clip: frame, opacity: 1., ops: 0 };
    let label = FieldLabel::read(snap.layout, snap.session, &layer).ok()??;
    if !live.page.types_secret() && loom_runtime::controls::field_capture::protected_ancestor(snap.session, instance as usize) { return None }
    let typed = if label.hint { "" } else { live.page.field_edit()?.text() };
    let (shown, end) = if label.hint { ("", 0) } else { (&*label.text, label.suffix.map_or(label.text.len(), |(at, _)| at)) };
    let start = end.checked_sub(typed.len())?;
    let units = shown.get(..start)?.encode_utf16().count();
    let wraps = label.lines.is_some_and(|lines| lines.multiline());
    let is_in_label = shown.get(start..end) == Some(typed);
    let typed = TypedPart { units: units..units + typed.encode_utf16().count(), align: label.align, wraps, opens_line: label.lines.is_some_and(|lines| lines.opens_line(shown)) };
    let area = label.clip();
    let line = if wraps && !label.centers_lines { Frame { height: 0., ..area } } else { area };
    let mut rows = measured_rows(&snap, &live.metrics, instance, line, shown, Some(typed))?;
    rows.area = Frame { width: area.width + 1., ..area };
    let window = if (wraps || snap.layout.token_state(instance).is_some()) && is_in_label && !label.hint {
        shown_window(live, focused, &mut rows, area, label.centers_lines, &label.text, start..end)
    } else { None };
    Some((rows, window))
}

fn shown_window(live: &mut super::LivePage, identity: loom_runtime::identity::InstanceId, rows: &mut Rows, band: Frame, centered: bool, label: &str, typed: std::ops::Range<usize>) -> Option<FieldWindow> {
    use loom_runtime::controls::{field_label::FieldLines, field_window::show_rows};
    let typing = live.page.typing().filter(|typing| typing.identity == identity)?;
    let (asked, caret) = (typing.drag.hold().view, Caret { index: typing.editor.edit.caret(), upstream: typing.editor.edit.upstream });
    let kept = live.page.field_window().filter(|window| window.identity == identity).map_or(0., |window| window.scroll);
    let count = rows.rows.len();
    let shown = show_rows(rows, band, centered, caret, asked, kept)?;
    let text = label.get(typed.clone())?;
    let byte = |unit: usize| typed.start + text.char_indices().scan(0, |before, (at, letter)| {
        let found = (*before, at);
        *before += letter.len_utf16();
        Some(found)
    }).find(|&(before, _)| before >= unit).map_or(text.len(), |(_, at)| at);
    let first = &rows.rows[shown.rows.start];
    let from = if shown.rows.start == 0 { 0 } else { byte(first.units.start) };
    let to = if shown.rows.end == count { label.len() } else { byte(rows.rows[shown.rows.end - 1].units.end) };
    let reads = FieldLines::paragraph_directions(label.get(from..to)?, std::iter::once(0)).next()?;
    let mark = (reads != first.right_to_left).then_some(if first.right_to_left { '\u{200f}' } else { '\u{200e}' });
    Some(FieldWindow { identity, scroll: shown.scroll, overflow: shown.overflow, area: rows.area, asked, text: from..to, mark })
}

pub(super) struct TypedPart {
    units: std::ops::Range<usize>,
    align: loom_runtime::layout::style::Align,
    wraps: bool,
    opens_line: bool,
}

impl TypedPart {
    fn empty_row(&self, unit: usize, area: Frame, y: f64, height: f64) -> loom_runtime::controls::typing::Row {
        use loom_runtime::{controls::{caret_places::{CaretPlaces, Letter}, typing::Row}, layout::style::Align};
        let x = match self.align {
            Align::Center => area.x + area.width / 2.,
            Align::End => area.x + area.width,
            _ => area.x,
        };
        let place = Letter { start: unit, end: unit, leading: x, trailing: x, rtl: false };
        Row { units: unit..unit, y, height, places: CaretPlaces::new(&[place], false, false), ..Row::default() }
    }
}

pub(super) fn measured_rows(snap: &loom_runtime::page::Snapshot<'_, '_>, metrics: &Measurements, instance: u32, area: Frame, text: &str, typed: Option<TypedPart>) -> Option<Rows> {
    use loom_runtime::controls::{caret_places::{CaretPlaces, Letter}, field_label::{FieldLines, LINE_BREAKS}, typing::Row};
    if typed.is_none() && loom_runtime::controls::field_capture::protected_ancestor(snap.session, instance as usize) { return None }
    if text.is_empty() {
        let typed = typed.unwrap_or(TypedPart { units: 0..0, align: loom_runtime::layout::style::Align::Start, wraps: false, opens_line: false });
        let empty = |y, height| typed.empty_row(0, area, y, height);
        let line = measured_rows(snap, metrics, instance, area, " ", Some(TypedPart { units: 0..0, ..typed }));
        let row = line.as_ref().and_then(|line| line.rows.first()).map_or_else(|| empty(area.y, area.height), |row| empty(row.y, row.height));
        return Some(Rows { rows: vec![row], area });
    }
    let mut bytes = super::host::text_rows(snap, instance, text, area, typed.as_ref().map(|typed| (typed.align, typed.wraps)))?;
    metrics.hosted.as_ref()?.asker.ask_with(super::host::TEXT_ROWS, &mut bytes, |reply| packet(reply, |value| {
        let (mut rows, mut advance) = (Vec::new(), 0.);
        let mut characters = loom_strings::characters(text);
        let (mut unit, mut byte) = (0, 0);
        for &line in list(value)? {
            let &[at, y, height, positions, ref look @ ..] = list(line)? else { return None };
            let (y, height) = (scalar(y)?, scalar(height)?);
            let band = match look {
                [] => None,
                &[ascent, leading, line_height] => {
                    let ascent = scalar(ascent)?;
                    advance = scalar(line_height)?;
                    let band = crate::find_text::selection_band(y + ascent, scalar(line_height)?, height - ascent, scalar(leading)?);
                    Some([band.y, band.height])
                }
                _ => return None,
            };
            let first: usize = integer(at)?;
            let xs = list(positions)?;
            let edges = if typed.is_some() { 2 } else { 1 };
            let last = first.checked_add((xs.len() / edges).checked_sub(1)?)?;
            let mut end = last;
            let mut letters = Vec::new();
            let row_start = byte as u32;
            while unit < last {
                let start = unit;
                let character = characters.next()?;
                unit += character.encode_utf16().count();
                byte += character.len();
                if start < first { continue }
                if typed.is_some() && character.ends_with(LINE_BREAKS) {
                    end = start;
                    continue;
                }
                let leading = scalar(*xs.get(edges * (start - first))?)?;
                let trailing = scalar(*xs.get(edges * (unit - first) + edges - 1)?)?;
                letters.push(Letter { start, end: unit, leading, trailing, rtl: leading > trailing });
            }
            let mut units = first..end;
            let mut rtl = letters.first().is_some_and(|l| l.rtl);
            if let Some(TypedPart { units: part, .. }) = &typed {
                rtl = FieldLines::paragraph_directions(text, std::iter::once(row_start)).next()?;
                if first > part.end || last < part.start || last == part.start && first < last && !part.is_empty() { continue }
                units = first.max(part.start)..end.min(part.end);
                letters.retain(|l| units.start <= l.start && l.end <= units.end);
                if letters.is_empty() {
                    let x = scalar(*xs.get(edges * (units.start - first))?)?;
                    letters.push(Letter { start: units.start, end: units.start, leading: x, trailing: x, rtl: false });
                }
                for letter in &mut letters { (letter.start, letter.end) = (letter.start - part.start, letter.end - part.start); }
                units = units.start - part.start..units.end - part.start;
            }
            rows.push(Row { units, y, height, band, right_to_left: rtl, places: CaretPlaces::new(&letters, rtl, false) });
        }
        if let Some(typed) = typed.as_ref().filter(|typed| typed.opens_line)
            && let Some((y, height)) = rows.last().map(|row| (row.y + advance, row.height))
        {
            rows.push(typed.empty_row(typed.units.len(), area, y, height));
        }
        Some(Rows { rows, area })
    }))
}

fn typing_guard(live: &super::LivePage) -> u32 {
    if live.display_link { live.page.typing_guard() } else { live.page.types_secret().into() }
}

fn wordless_edit(w: &mut frame::Writer, live: &super::LivePage, caret: u32) -> Option<()> {
    if !live.display_link { return Some(()) }
    [0, typing_guard(live), caret, caret, u32::MAX, u32::MAX, 0].into_iter().try_for_each(|number| w.u32(number))
}

fn field_reply(live: &mut super::LivePage, question: &[Input<'_>], header: Vec<u8>) -> Option<Vec<u8>> {
    let mut w = frame::Writer(header);
    let state = matches!(question, [Input::Text("state")]);
    let input_state = |mut w: frame::Writer, guards: u32, text: bool,
                       selection: std::ops::Range<usize>, marked: Option<std::ops::Range<usize>>| {
        w.u32(guards | u32::from(text || selection.end > 0) << 4)?;
        w.count(selection.start)?;
        w.count(selection.len())?;
        w.u32(marked.as_ref().map_or(u32::MAX, |r| r.start as u32))?;
        w.count(marked.map_or(0, |r| r.len()))?;
        Some(w.0)
    };
    let question = if let [Input::Text("drag")] = question {
        let offered = live.page.offered_drag().is_some();
        w.byte(u8::from(offered))?;
        &[][..]
    } else {
        question
    };
    let identity = live.page.focused_identity()?;
    if state && live.display_link && let Some(editor) = live.code.as_deref() && live.page.entry_frame().is_some() {
        let (selection, marked) = editor.typing();
        return input_state(w, 0, false, selection, marked);
    }
    if question.is_empty() && live.display_link && let Some(answer) = super::code::asked(live, &[]) {
        w.put(&answer)?;
        return Some(w.0);
    }
    let offset = match question {
        &[start, _] => Some(integer(start)?),
        _ => None,
    };
    if let Some((caret, Frame { x, y, width, height })) = live.page.code_caret(offset) {
        if state { return input_state(w, typing_guard(live), false, caret..caret, None).filter(|_| live.display_link) }
        if question.is_empty() {
            w.put(&identity.0.to_le_bytes())?;
            wordless_edit(&mut w, live, caret as u32)?;
        }
        w.floats(&[x, y, width, height])?;
        w.count(caret)?;
        return (question.len() != 3).then_some(w.0);
    }
    if let Some(Frame { x, y, width, height }) = live.page.entry_frame() {
        if state { return input_state(w, typing_guard(live), false, 0..0, None).filter(|_| live.display_link) }
        if question.is_empty() {
            w.put(&identity.0.to_le_bytes())?;
            wordless_edit(&mut w, live, 0)?;
        }
        w.floats(&[x, y, width, height])?;
        return Some(w.0);
    }
    if (state || question.is_empty()) && let Some(Frame { x, y, width, height }) = live.page.time_frame() {
        if state { return input_state(w, typing_guard(live), false, 0..0, None).filter(|_| live.display_link) }
        w.put(&identity.0.to_le_bytes())?;
        wordless_edit(&mut w, live, 0)?;
        if live.display_link { w.floats(&[x, y, width, height])? }
        return Some(w.0);
    }
    if state || question.is_empty() {
        live.page.follow_field_text(&field_rules(TYPING.get())).ok()?;
    }
    if state {
        let edit = live.page.field_edit()?;
        let guards = typing_guard(live);
        return input_state(w, guards, guards & 1 == 0 && !edit.text().is_empty(), edit.selection(), edit.marked());
    }
    let rows = match own_host(&live.page) {
        Some(host) => (host.rows)(FieldRows { layout: live.page.snapshot().ok()?.layout, other: None }),
        None if question.is_empty() => Default::default(),
        None => mac_rows(live)?,
    };
    let frame = |units, upstream| {
        let Frame { x, y, width, height } = rows.frame(units, upstream);
        [x, y, width, height]
    };
    match question {
        [] => {
            let secret = live.page.types_secret();
            let undo = live.page.typing().filter(|typing| typing.identity == identity).map(|typing| typing.editor.edit.undo_depth());
            let edit = live.page.field_edit()?;
            let text = if secret { "" } else { edit.text() };
            let marked = edit.marked().map_or([u32::MAX; 2], |marked| [marked.start as u32, marked.end as u32]);
            w.put(&identity.0.to_le_bytes())?;
            w.count(text.len())?;
            w.put(text.as_bytes())?;
            w.u32(typing_guard(live))?;
            for number in [edit.anchor() as u32, edit.caret() as u32, marked[0], marked[1], undo.unwrap_or_else(|| edit.undo_depth()) as u32] {
                w.u32(number)?;
            }
            w.floats(&frame(edit.selection(), edit.upstream))?;
        }
        &[start, end] => {
            let units = integer(start)?..integer(end)?;
            if live.display_link {
                let edit = live.page.field_edit()?;
                if units.start > edit.length() || units.end < units.start { return None }
                let first = edit.snapped(units.start);
                let stop = rows.rows.iter().find(|row| row.units.end > first).map_or(edit.length(), |row| row.units.end);
                let last = edit.snapped(units.end.min(stop)).max(first);
                w.floats(&frame(first..last, false))?;
                w.count(first)?;
                w.count(last - first)?;
            } else { w.floats(&frame(units, false))?; }
        }
        &[x, y, Input::Null] => {
            let p = point(x, y)?;
            let index = match own_host(&live.page) {
                Some(host) => (host.spot)(live.page.snapshot().ok()?.layout, p, false)?.index,
                None => rows.caret_at(p)?,
            };
            w.count(index)?
        }
        _ => return None,
    }
    Some(w.0)
}

pub(super) fn reopen(live: &mut super::LivePage, name: &str, selection: Option<[usize; 2]>, surface: Surface) {
    use loom_runtime::controls::typing::InputTarget;
    if type_into(live, Typed::Find(InputTarget::Name(name), Found::Caret), surface).is_none() { return }
    if let Some(range) = selection && live.page.field_edit().is_some_and(|edit| range[1] <= edit.length()) {
        type_into(live, Typed::Select(range), surface);
    }
    track_editor(live);
}

fn type_into(live: &mut super::LivePage, input: Typed<'_>, surface: Surface) -> Option<Vec<u8>> {
    typed_reply(live, input, surface, false)
}

fn land<'t>(live: &mut super::LivePage, point: Point, text: &'t str, surface: Surface, report: bool) -> Option<loom_runtime::controls::typing::Outcome<'t>> {
    use loom_runtime::controls::typing::{InputTarget, Outcome};
    let host = TYPING.get();
    let rules = field_rules(host);
    let hit = if text.is_empty() { None } else { live.page.text_drop_at(point).ok()? };
    let Some(hit) = hit else { return Some(Outcome::default()) };
    let field = live.page.snapshot().ok()?.session.instances().get(hit.instance as usize)?.identity;
    let (mut committed, mut offset) = (None, None);
    if live.page.focused_identity() != Some(field) {
        if !live.page.takes_text(hit.instance, text, &rules, SYSTEM).ok()? { return Some(Outcome::default()) }
        let layout = live.page.snapshot().ok()?.layout;
        let shown = layout.content(live.page.snapshot().ok()?.session, hit.instance).ok()?.0;
        offset = if shown.is_empty() { Some(0) } else { host.and_then(|host| (host.rows)(FieldRows { layout, other: Some((field, &shown)) }).caret_at(point)) };
        let find = Typed::Find(InputTarget::Mounted(field), Found::Caret);
        committed = live.page.edit_input(find, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, report).ok()?.stored;
    }
    let is_open = live.page.focused_identity() == Some(field);
    let offset = if is_open { offset } else { None }.or_else(|| host.filter(|_| is_open).and_then(|host| (host.spot)(live.page.snapshot().ok()?.layout, point, false)).map(|spot| spot.index));
    let input = Typed::Land { point, offset, text };
    let outcome = live.page.continue_edit(input, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, report).ok()?;
    Some(Outcome { stored: outcome.stored.or(committed), ..outcome })
}

fn typed_reply(live: &mut super::LivePage, input: Typed<'_>, surface: Surface, report: bool) -> Option<Vec<u8>> {
    if live.page.edit_menus().open().is_some() && takes_typing(&mut live.page, &input, surface.now) {
        let mut w = frame::Writer(b"LPU1".to_vec());
        w.byte(1)?;
        live.surface = surface;
        if report {
            let end = w.0.len();
            w.count(end)?;
        } else {
            w.count(0)?;
        }
        live.page.step(&[], &[], surface, &mut live.metrics).ok()?;
        return chosen(&mut live.page, w.0);
    }
    let before = live.page.snapshot().ok()?.session.revision();
    if super::code::takes(live, &input).is_some() {
        live.surface = surface;
        let mut w = frame::Writer(b"LPU1".to_vec());
        w.byte(1)?;
        let end = if report { w.0.len() } else { 0 };
        if report {
            w = frame::Writer(super::state::outcome(live, before, w)?);
        }
        w.count(end)?;
        return Some(w.0);
    }
    let system = SYSTEM;
    let press = match input {
        Typed::Focus(_, press) => press,
        _ => None,
    };
    let rules = field_rules(TYPING.get());
    let host = own_host(&live.page);
    let selected = press.is_some_and(|p| p.clicks == 1 && !p.extends) && live.page.field_edit().is_some_and(|edit| !edit.selection().is_empty() && edit.marked().is_none());
    let rows = if selected || matches!(input, Typed::Key { .. }) {
        match host {
            Some(host) => (host.rows)(FieldRows { layout: live.page.snapshot().ok()?.layout, other: None }),
            None => mac_rows(live).unwrap_or_default(),
        }
    } else { Rows::default() };
    let focused = live.page.focused_identity();
    let room = press.and_then(|_| field_room(&live.page));
    let snap = live.page.snapshot().ok()?;
    let held_token = press.is_some() && snap.layout.holds_token();
    let prior = snap.revision;
    let input = if let Typed::Drop { point, flags, .. } = input {
        let shown = if host.is_none() { mac_rows(live) } else { None };
        let offset = live.page.drop_field(point, flags, &rules, system, surface, &mut live.metrics, |layout, other| {
            let Some(host) = host else { return other.map_or_else(|| shown.as_ref()?.caret_at(point), |_| None) };
            match other {
                None => (host.spot)(layout, point, false).map(|hit| hit.index),
                Some(_) => (host.rows)(FieldRows { layout, other }).caret_at(point),
            }
        }).ok()?;
        Typed::Drop { point, offset, flags }
    } else {
        input
    };
    let mut outcome = if let Typed::Land { point, text, .. } = input {
        land(live, point, text, surface, report)?
    } else {
        live.page.edit_input(input, &rules, &rows, system, surface, &mut live.metrics, report).ok()?
    };
    if live.metrics.missing {
        return None;
    }
    if let Some(press @ Press { point, clicks, extends }) = press.filter(|_| outcome.handled && !held_token && live.page.entry_frame().is_none() && live.page.code_caret(None).is_none()) {
        let single = clicks <= 1;
        live.page.press_field(room, focused, true, surface.now);
        if host.is_none() && focused != live.page.focused_identity() && let Some(typing) = live.page.typing() {
            typing.drag.press(Some([0., 0.]), true, surface.now);
        }
        let hit = match host {
            Some(host) => (host.spot)(live.page.snapshot().ok()?.layout, point, !single),
            None => mac_rows(live).and_then(|rows| rows.caret_at(Point { y: point.y.max(rows.area.y + 1.).min(rows.area.y + rows.area.height), ..point })).map(|index| Caret { index, upstream: false }),
        };
        if let Some(hit) = hit {
            let moving = selected && focused == live.page.focused_identity()
                && live.page.typing().is_some_and(|field| field.hold_selection(press, hit.index, &rows));
            if !moving {
                let input = Typed::hit(hit, clicks, extends);
                live.page.continue_edit(input, &rules, &rows, system, surface, &mut live.metrics, report).ok()?;
            }
        }
    }
    live.surface = surface;
    let mut w = frame::Writer(b"LPU1".to_vec());
    track_editor(live);
    if report {
        live.page.perform_entry_reports(&outcome, surface, &mut live.metrics).ok()?;
        let is_seated = live.is_led_in_window();
        if live.display_link || is_seated { live.page.submit_fields(&mut outcome, surface, &mut live.metrics).ok()?; }
        if is_seated {
            for (at, report) in &outcome.reports {
                match report {
                    Report::Secret(name, text) => live.keep_secret(name, text)?,
                    Report::Submit(code) => if let Some(name) = live.page.secret_name(*at) { live.keep_secret(&name, code)? },
                    _ => {}
                }
            }
            outcome.reports.retain(|(_, report)| !matches!(report, Report::Secret(..) | Report::Submit(_)));
        }
        let tells_time = live.page.host_holds_focus();
        outcome.reports.retain(|(at, report)| match report {
            Report::Finished(_) | Report::Secret(..) => true,
            Report::Submit(_) => live.page.secret_name(*at).is_some(),
            Report::Time(_) => tells_time,
            _ => false,
        });
        if matches!(outcome.stored, Some((Keeper::Slot(_), _))) || live.page.typing().is_some_and(|field| field.secure()) {
            outcome.stored = None;
        }
    }
    let mut flags = outcome.handled as u8;
    flags |= if outcome.copied.is_some() { 2 } else { 0 };
    flags |= match &outcome.stored {
        Some((Keeper::Slot(_), _)) => 4,
        Some((Keeper::Name(_), _)) => 128,
        None => 0,
    };
    flags |= if outcome.left { 8 } else { 0 };
    flags |= if outcome.returned { 16 } else { 0 };
    flags |= if !outcome.reports.is_empty() { 32 } else { 0 };
    flags |= if outcome.refused { 64 } else { 0 };
    w.byte(flags)?;
    if let Some(copied) = &outcome.copied {
        w.count(copied.len())?;
        w.put(copied.as_bytes())?;
    }
    if let Some((keeper, typed)) = &outcome.stored {
        match keeper {
            Keeper::Slot(slot) => w.count(*slot as usize)?,
            Keeper::Name(name) => {
                w.count(name.len())?;
                w.put(name.as_bytes())?;
            }
        }
        w.count(typed.len())?;
        w.put(typed.as_bytes())?;
    }
    if !outcome.reports.is_empty() {
        w.count(outcome.reports.len())?;
        let instances = live.page.snapshot().ok()?.session.instances();
        for (at, report) in outcome.reports {
            use loom_runtime::layout::tree::Kind;
            let place = instances.iter().take(at).filter(|item| matches!(Kind::from_code(item.kind), Some(Kind::TimePicker | Kind::KeyEntry | Kind::CodeField))).count();
            w.count(place)?;
            w.byte(match &report {
                Report::Submit(_) | Report::Finished(_) => 1,
                Report::Entry(Action::Focus(_)) => 2,
                Report::Code(..) => 3,
                Report::Remove => 4,
                Report::Secret(..) => 5,
                _ => 0,
            })?;
            match report {
                Report::Time(time) => time.with_record(|value| library::input(&mut w, value))?,
                Report::Submit(text) | Report::Finished(text) => library::input(&mut w, Input::Text(&text))?,
                Report::Secret(name, text) => library::input(&mut w, Input::Record(&[("name", Input::Text(&name)), ("text", Input::Text(&text))]))?,
                Report::Remove => library::input(&mut w, Input::Null)?,
                Report::Code(code, kind) => library::input(&mut w, Input::Record(&[("code", Input::Text(&code)), ("kind", Input::Text(kind))]))?,
                Report::Entry(action) => action.with_record(|value| library::input(&mut w, value)).unwrap_or_else(|| w.byte(0))?,
            }
        }
    }
    if report {
        let end = w.0.len();
        let session = live.page.snapshot().ok()?.session;
        if before != session.revision() || !session.effects().is_empty() {
            w = frame::Writer(super::state::outcome(live, before, w)?);
        }
        w.count(end)?;
        return Some(w.0);
    }
    w.count(0)?;
    if prior != live.page.revision().ok()? {
        live.page.ensure_display().ok()?;
        w.put(&frame::encode(live.page.snapshot().ok()?)?)?;
    }
    Some(w.0)
}

/// The open edit menu hears the keys, the letters and the presses the editor of a field is told. Any other
/// change of the text closes it and goes on to the field.
fn takes_typing(page: &mut loom_runtime::page::Page<'_>, input: &Typed<'_>, now: f64) -> bool {
    use loom_runtime::controls::{keyboard::{COMMAND, CONTROL, OPTION, SHIFT}, menu::UnicodeMenuText};
    match *input {
        Typed::Key { code, flags, .. } => {
            let name = match code {
                53 => "escape",
                36 | 76 if flags & (SHIFT | CONTROL | OPTION | COMMAND) == 0 => "return",
                125 => "down",
                126 => "up",
                123 => "left",
                124 => "right",
                49 => "space",
                _ => "",
            };
            let menus = page.edit_menus();
            menus.take(&UnicodeMenuText, &loom_runtime::controls::batch::Input::Key(name));
            true
        }
        Typed::Text(text) => {
            let _ = page.edit_menus().type_text(&UnicodeMenuText, text, now);
            true
        }
        Typed::Focus(_, Some(press)) => {
            page.edit_menus().press(press.point);
            true
        }
        Typed::Drag(press) => {
            page.edit_menus().point_at(press.point);
            true
        }
        // an input method that marks a word again changes nothing of the text
        Typed::Replace { range: [from, to], text, marked: Some(_) } if page.typing().is_some_and(|typing| {
            typing.editor.edit.text().encode_utf16().skip(from).take(to.saturating_sub(from)).eq(text.encode_utf16())
        }) => false,
        Typed::Paste(_) | Typed::Marked { .. } | Typed::Replace { .. } | Typed::Land { .. } => {
            page.edit_menus().close();
            false
        }
        _ => false,
    }
}

pub(super) fn select_to(live: &mut super::LivePage, point: Point, surface: Surface) -> Option<()> {
    if live.display_link && own_host(&live.page).is_none() {
        if !live.page.typing()?.drag.is_held() { return None }
        let rows = mac_rows(live)?;
        let point = live.page.pull_field(point, surface.now).unwrap_or(point);
        let index = rows.caret_at(point)?;
        let rules = field_rules(None);
        let hit = Typed::hit(Caret { index, upstream: false }, 1, true);
        live.page.edit_input(hit, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, true).ok()?;
        return Some(());
    }
    let host = own_host(&live.page)?;
    let hit = live
        .page
        .drag_field(point, surface.now, host.room, host.spot)?;
    type_into(live, Typed::hit(hit, 1, true), surface).map(|_| ())
}

pub(super) fn follow_editor_press(live: &mut super::LivePage, event: &Control<'_>, surface: Surface, modifiers: u32) -> Option<bool> {
    use loom_runtime::controls::typing::InputTarget;
    let extends = modifiers & loom_runtime::controls::keyboard::SHIFT != 0;
    let edit = match *event {
        Control::ClickPress { point, clicks } if live.pressed_entry.is_some() => {
            live.pressed_search = None;
            Typed::Focus(None, Some(Press { point, clicks: clicks.into(), extends }))
        }
        Control::MovePress { point, .. } if live.pressed_entry.is_some() => {
            if live.pressed_entry != live.page.focused_identity() { return Some(false) }
            Typed::Drag(Press { point, clicks: 1, extends })
        }
        Control::ClickPress { point, .. } if surface.renders_frames => {
            live.pressed_search = live.page.search_clear_press(point, surface.grid.factor).ok()?;
            return Some(false);
        }
        Control::ClickPress { point, .. } => {
            let pressed = live.page.search_press(point, surface.grid.factor).ok()?;
            live.pressed_search = pressed.and_then(|(field, clears)| clears.then_some(field));
            match pressed {
                Some((field, false)) if live.page.focused_identity() != Some(field) => Typed::Find(InputTarget::Mounted(field), Found::Caret),
                _ => return Some(false),
            }
        }
        Control::Release { point, cancelled, .. } => {
            let Some(field) = live.pressed_search.take().filter(|_| !cancelled) else { return Some(false) };
            match live.page.search_clear_release(field, point, surface.grid.factor).ok()? {
                None => return Some(false),
                Some(_) if live.page.focused_identity() != Some(field) => Typed::CancelSearch(field),
                Some((_, true)) => return live.page.write_host_field(field, "", surface, &mut live.metrics).ok(),
                Some(_) => Typed::Focus(None, None),
            }
        }
        Control::CancelPress => {
            live.pressed_search = None;
            return Some(false);
        }
        _ => return Some(false),
    };
    if live.page.edit_menus().open().is_some() && takes_typing(&mut live.page, &edit, surface.now) {
        live.page.step(&[], &[], surface, &mut live.metrics).ok()?;
        return Some(true);
    }
    let rules = field_rules(TYPING.get());
    let outcome = live.page.edit_input(edit, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, true).ok()?;
    live.page.perform_entry_reports(&outcome, surface, &mut live.metrics).ok()?;
    track_editor(live);
    Some(true)
}

pub(super) fn new_drag_offer(live: &mut super::LivePage, revision: u64) -> Option<String> {
    if live.drag_revision == Some(revision) && live.page.typing().is_some_and(|field| field.active_drag().is_some()) {
        return None;
    }
    let offer = live.page.offered_drag();
    let text = (live.drag_revision.is_some() != offer.is_some()).then(|| offer.map_or("", |drag| drag.text()).to_owned());
    live.drag_revision = offer.map(|_| revision);
    text
}

pub(super) fn pick_token(live: &mut super::LivePage, surface: Surface, report: bool) -> Option<Option<Vec<u8>>> {
    let Some(field) = live.page.pending_token_field() else { return Some(None) };
    let find = Typed::Find(loom_runtime::controls::typing::InputTarget::Mounted(field), Found::Caret);
    if !report {
        return type_into(live, find, surface).map(Some);
    }
    let rules = field_rules(TYPING.get());
    let outcome = live.page.continue_edit(find, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, true).ok()?;
    live.page.perform_entry_reports(&outcome, surface, &mut live.metrics).ok()?;
    let mut answer = None;
    if let Some((Keeper::Name(name), text)) = outcome.stored {
        let mut edit = frame::Writer(b"LPU1".to_vec());
        edit.byte(128 | outcome.handled as u8)?;
        edit.string(&name)?;
        edit.string(&text)?;
        answer = Some(edit.0);
    }
    track_editor(live);
    Some(answer)
}

pub(super) fn follow_press(live: &mut super::LivePage, event: &Control<'_>, surface: Surface, modifiers: u32) -> Option<Vec<u8>> {
    match *event {
        Control::ClickPress { point, .. } => {
            live.pressed_search = live.page.search_clear_press(point, surface.grid.factor).ok().flatten();
        }
        Control::MovePress { point, .. } if live.pressed_search.is_none() => {
            if !live.page.typing().is_some_and(|field| field.lift_text(point)) {
                select_to(live, point, surface);
            }
        }
        Control::Release { point, cancelled, .. } if live.pressed_search.is_some() => {
            let identity = live.pressed_search.take()?;
            if cancelled { return None; }
            let (_instance, clear) = live.page.search_clear_release(identity, point, surface.grid.factor).ok()??;
            if live.page.focused_identity() != Some(identity) {
                return type_into(live, Typed::CancelSearch(identity), surface);
            }
            if clear {
                let end = live.page.field_edit()?.length();
                return type_into(live, Typed::Replace { range: [0, end], text: "", marked: None }, surface);
            }
            return type_into(live, Typed::Focus(None, None), surface);
        }
        Control::Release { point, .. } if live.page.typing().is_some_and(|field| field.holds_text()) => {
            let flags = ((modifiers & 4) << 17) | ((modifiers & 16) << 16);
            return type_into(live, Typed::Drop { point, offset: None, flags }, surface);
        }
        Control::CancelPress => {
            live.pressed_search = None;
            if let Some(typing) = live.page.typing() {
                typing.release_press();
            }
        }
        Control::Release { .. } => {
            if let Some(typing) = live.page.typing() {
                typing.release_press();
            }
        }
        _ => {}
    }
    None
}

pub(super) fn slide(scroll: Input<'_>, distance: Input<'_>) -> Option<Option<(u32, f64)>> {
    Some(match scroll {
        Input::Null => None,
        _ => Some((integer(scroll)?, scalar(distance)?)),
    })
}

pub(super) fn press_handler(event: Control<'_>) -> Option<Control<'static>> {
    match event {
        Control::ClickPress { point, .. } => Some(Control::PressHandlerBegin { point, replacing: true }),
        Control::DoubleTap { point, clicks } if clicks >= 2 => Some(Control::PressHandlerEnd { point: Some(point) }),
        Control::Release { point, .. } => Some(Control::PressHandlerEnd { point: Some(point) }),
        Control::CancelPress => Some(Control::PressHandlerEnd { point: None }),
        _ => None,
    }
}

pub(super) fn hover_of_held_move(page: &loom_runtime::page::Page<'_>, point: Point) -> Option<Control<'static>> {
    (!page.is_reordering()).then_some(Control::Hover { point, leave_local: None, content_changed: false })
}

pub(super) fn scene_input_of(page: &mut loom_runtime::page::Page<'_>, event: Control<'_>) -> Option<Vec<SceneEvent>> {
    match event {
        Control::ClickPress { point, .. } => page.scene_input(0, point),
        Control::MovePress { point, .. } => page.scene_input(1, point),
        Control::Release { point, cancelled, .. } => page.scene_input(if cancelled { 8 } else { 2 }, point),
        Control::CancelPress => page.scene_input(8, Point::default()),
        _ => return Some(Vec::new()),
    }
    .ok()
}

pub(super) fn scene_args(scene: &[SceneEvent]) -> Vec<[Input<'_>; 4]> {
    scene.iter().map(|(_, id, [x, y, z, _])| [Input::Text(id), Input::Double(*x), Input::Double(*y), Input::Double(*z)]).collect()
}

pub(super) fn scene_handlers<'a>(scene: &[SceneEvent], args: &'a [[Input<'a>; 4]]) -> Vec<Event<'a>> {
    scene.iter().zip(args).filter_map(|((name, _, _), args)| (!name.is_empty()).then_some(Event::Handler(name, args))).collect()
}

pub(super) fn second_click(page: &loom_runtime::page::Page<'_>, row: &[Input<'_>]) -> Option<Control<'static>> {
    match *row {
        [Input::Int(1), x, y, _, Input::Bool(false), Input::Int(2)] if page.lifted_row_hole().is_none() && !page.holds_body() && !page.holds_scene() => {
            Some(Control::DoubleTap { point: point(x, y)?, clicks: 2 })
        }
        _ => None,
    }
}

pub(super) fn missed_layers(ids: &[Input<'_>]) -> Option<Vec<loom_runtime::identity::InstanceId>> {
    ids.iter().map(|&id| match id {
        Input::Int(id) => Some(loom_runtime::identity::InstanceId(id as u64)),
        _ => None,
    }).collect()
}

pub(super) fn native_scroll_record(record: &[u8]) -> Option<native_scroll::Input> {
    fn take<const N: usize>(record: &mut &[u8]) -> Option<[u8; N]> {
        let (head, rest) = record.split_first_chunk()?;
        *record = rest;
        Some(*head)
    }
    fn number(record: &mut &[u8]) -> Option<f64> {
        Some(f64::from_le_bytes(take(record)?)).filter(|n| n.is_finite())
    }
    fn word(record: &mut &[u8]) -> Option<Option<u32>> {
        let word = u32::from_le_bytes(take(record)?);
        Some((word != u32::MAX).then_some(word))
    }
    const WHEEL: u8 = 3;
    const FRAME: u8 = 10;
    let mut left = record;
    let [kind, flags] = take(&mut left)?;
    let allowed = match kind {
        WHEEL => 127,
        FRAME => 112,
        _ => return None,
    };
    if flags & !allowed != 0 {
        return None;
    }
    let slid = word(&mut left)?;
    let [now, frame_target] = [(); 2].map(|()| number(&mut left));
    let period = f64::from_le_bytes(take(&mut left)?);
    let from_link = flags & 64 != 0;
    let period = if from_link { loom_animation_clock::clamped_frame_period(period) } else { period };
    let [rate_divisor, scale, distance] = [(); 3].map(|()| number(&mut left));
    let mut clock = Clock {
        now: now?,
        frame_target: frame_target?,
        frame_period: Some(period).filter(|period| period.is_finite())?,
        rate_divisor: rate_divisor?,
        replays: flags & 16 != 0,
        screen_rate: None,
    };
    let (scale, distance) = (scale?, distance?);
    let wheel = if kind == WHEEL {
        let [phase, momentum] = take(&mut left)?;
        let count = u32::from_le_bytes(take(&mut left)?);
        let forced = word(&mut left)?;
        let [x, y, dx, dy, raw_x, raw_y, time, applied, rate] = [(); 9].map(|()| number(&mut left));
        let mut event = ScrollEvent::new([dx?, dy?], time?, GesturePhase(phase.into()));
        event.unaccelerated = [raw_x?, raw_y?];
        event.momentum_phase = GesturePhase(momentum.into());
        event.scroll_count = count.into();
        clock.screen_rate = Some(rate?).filter(|&rate| rate >= 0.);
        Some(Wheel {
            point: Point { x: x?, y: y? },
            event,
            precise: flags & 1 != 0,
            can_defer: flags & 2 != 0,
            holds: flags & 4 != 0,
            bounces: flags & 8 != 0,
            forced,
            applied: applied?,
        })
    } else {
        None
    };
    left.is_empty().then_some(native_scroll::Input {
        clock,
        scale,
        slide: slid.map(|slid| (slid, distance)),
        heard: flags & 32 != 0,
        wheel,
    })
}

fn native_scroll_answer(consumed: bool, report: &native_scroll::Report) -> Option<Vec<u8>> {
    let course = match report.course {
        Some(native_scroll::Course::Drag { .. }) => 2,
        Some(native_scroll::Course::Glide { .. }) => 4,
        None => 0,
    };
    let flags = u8::from(report.framing)
        | course
        | u8::from(report.finished) << 3
        | u8::from(report.acquired) << 4
        | u8::from(report.same_course) << 5;
    let mut w = frame::Writer(Vec::with_capacity(160));
    w.byte(u8::from(consumed))?;
    w.byte(flags)?;
    w.floats(&[report.due])?;
    w.u32(report.touched.unwrap_or(u32::MAX))?;
    w.u32(u32::try_from(report.events.len()).ok()?)?;
    for &(scroll, started, gesture) in &report.events {
        w.u32(scroll)?;
        w.byte(u8::from(started) | u8::from(gesture) << 1)?;
    }
    w.u32(u32::try_from(report.moved.len()).ok()?)?;
    for &(scroll, offset, user) in &report.moved {
        w.u32(scroll)?;
        w.floats(&[offset])?;
        w.byte(u8::from(user))?;
    }
    if !report.same_course {
        match &report.course {
            Some(native_scroll::Course::Drag { scroll, values }) => {
                w.u32(*scroll)?;
                w.floats(values)?;
            }
            Some(native_scroll::Course::Glide { scroll, values }) => {
                w.u32(*scroll)?;
                w.floats(values)?;
            }
            None => {}
        }
    }
    Some(w.0)
}

pub(super) fn control(v: Input<'_>) -> Option<Control<'_>> {
    Some(match list(v)? {
        &[Input::Int(control::PRESS), x, y, clicks] | &[Input::Int(control::PRESS), x, y, clicks, Input::Bool(_)] => Control::ClickPress {
            point: point(x, y)?,
            clicks: integer(clicks)?,
        },
        &[Input::Int(control::RELEASE), x, y, local, Input::Bool(cancelled)] | &[Input::Int(control::RELEASE), x, y, local, Input::Bool(cancelled), Input::Int(_) | Input::Bool(_)] => Control::Release {
            point: point(x, y)?,
            window_local: optional_point(local)?,
            cancelled,
        },
        &[Input::Int(control::HOVER), x, y, leave, Input::Bool(content_changed)] => Control::Hover {
            point: point(x, y)?,
            leave_local: optional_point(leave)?,
            content_changed,
        },
        &[Input::Int(control::HOVER)] => Control::LeaveLook,
        &[Input::Int(control::HOVER), Input::Null, x, y] => Control::LeaveHover(point(x, y)?),
        &[Input::Int(control::HOVER), Input::Null] => Control::HoverAction { point: None, slide: None },
        &[Input::Int(control::HOVER), x, y, scroll, distance] => Control::HoverAction { point: Some(point(x, y)?), slide: slide(scroll, distance)? },
        &[
            Input::Int(control::WHEEL),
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
        &[Input::Int(control::PAGER_WHEEL), x, y, dx, dy, phase, momentum, Input::Bool(inverted)] => Control::PagerWheel {
            point: point(x, y)?,
            dx: scalar(dx)?,
            dy: scalar(dy)?,
            phase: Phase::from_flags(integer(phase)?),
            momentum: Phase::from_flags(integer(momentum)?),
            inverted,
        },
        &[Input::Int(control::KEY), Input::Text(key)]
        | &[Input::Int(control::KEY), Input::Text(key), Input::Bool(_)]
        | &[Input::Int(control::KEY), Input::Text(key), Input::Bool(_), Input::Bool(_)] if key.len() <= 128 => Control::Key(key),
        &[Input::Int(control::TRAVERSE), Input::Bool(forward)] => Control::Traverse { forward },
        &[Input::Int(control::REVEAL_FOCUS)] => Control::RevealFocus,
        &[Input::Int(control::MOVE_PRESS), x, y, threshold] => Control::MovePress {
            point: point(x, y)?,
            threshold: scalar(threshold)?.max(0.),
        },
        &[Input::Int(control::CANCEL_PRESS)] | &[Input::Int(control::CANCEL_PRESS), Input::Bool(_)] => Control::CancelPress,
        &[Input::Int(control::WHEEL_RULES), Input::Bool(rolls)] => Control::WheelRules { rolls, embedded: false },
        &[Input::Int(control::WHEEL_RULES), Input::Bool(rolls), Input::Bool(embedded)] => Control::WheelRules { rolls, embedded },
        &[Input::Int(control::WHEEL_FRAME)] => Control::WheelFrame,
        &[Input::Int(control::HOST_BOUNCES), Input::Bool(bounces)] => Control::HostBounces(bounces),
        &[Input::Int(control::STRETCH_EDGE), x, y, delta, Input::Bool(vertical)] => Control::StretchEdge { point: point(x, y)?, delta: scalar(delta)?, vertical },
        &[Input::Int(control::HOST_RESTS), Input::Bool(rests)] => Control::HostRests(rests),
        &[Input::Int(control::CANCEL_SCROLL)] => Control::CancelScroll,
        &[Input::Int(control::OVERHEARD), Input::Bool(only)] => Control::Overheard(only),
        &[Input::Int(control::CANCEL_PINCHES)] => Control::CancelPinches,
        &[Input::Int(control::DROP_HOLD)] => Control::DropHold,
        &[Input::Int(control::KEEPS_FOCUS)] => Control::HostPress { keeps_focus: true },
        &[Input::Int(control::BAR_PRESS), x, y] => Control::BarPress { point: point(x, y)? },
        &[Input::Int(control::LIFT_SPEED), x, y] => Control::LiftSpeed { velocity: point(x, y)? },
        &[Input::Int(control::DROP_SWIPE)] => Control::DropSwipe,
        &[Input::Int(control::SWIPE_RULES), Input::Bool(late), Input::Bool(trailing), Input::Bool(leading)] => Control::SwipeRules { late, refused: [trailing, leading] },
        &[Input::Int(control::LEAVE)] => Control::Leave,
        &[Input::Int(control::CHECK_HOLD), x, y] => Control::CheckHold {
            point: point(x, y)?,
            window_hit: true,
            shown: true,
        },
        &[Input::Int(control::CONTEXT_MENU), x, y] => Control::ContextMenu {
            point: point(x, y)?,
            segments: None,
        },
        &[Input::Int(control::PINCH), x, y, Input::Bool(rotate), phase, amount] => Control::Pinch {
            kind: if rotate { Pinch::Rotate } else { Pinch::Magnify },
            point: point(x, y)?,
            phase: Phase::from_flags(integer(phase)?),
            amount: scalar(amount)?,
        },
        &[Input::Int(control::DRAG_BEGIN), x, y] => Control::DragBegin { point: point(x, y)? },
        &[Input::Int(control::DRAG_BEGIN), x, y, Input::Bool(true)] => Control::RightDragBegin { point: point(x, y)? },
        &[Input::Int(control::DRAG_MOVE), x, y, threshold, modifiers] => Control::DragMove {
            point: point(x, y)?,
            threshold: scalar(threshold)?,
            modifiers: integer(modifiers)?,
        },
        &[Input::Int(control::DRAG_END | 21), x, y, threshold, modifiers] => Control::DragEnd {
            point: point(x, y)?,
            threshold: scalar(threshold)?,
            modifiers: integer(modifiers)?,
        },
        &[Input::Int(control::DOUBLE_TAP), x, y, clicks] => Control::DoubleTap {
            point: point(x, y)?,
            clicks: integer(clicks)?,
        },
        _ => return None,
    })
}

fn sign(v: Input<'_>) -> Option<(&str, Sign)> {
    Some(match list(v)? {
        &[Input::Int(sign::PULSE), Input::Text(name), start] => (name, Sign::Pulse { start: scalar(start)? }),
        &[Input::Int(sign::SHAKE), Input::Text(name), Input::Bool(whole)] => (name, Sign::Shake { whole, start: None }),
        &[Input::Int(sign::SHAKE), Input::Text(name), Input::Bool(whole), start] => (name, Sign::Shake { whole, start: Some(scalar(start)?) }),
        &[Input::Int(sign::LIGHT), Input::Text(name), start] => (name, Sign::Light { start: scalar(start)? }),
        &[Input::Int(sign::DARK), Input::Text(name)] => (name, Sign::Dark),
        _ => return None,
    })
}

pub(super) fn point_out(live: &mut super::LivePage, rows: &[Input<'_>]) -> Option<()> {
    if rows.is_empty() || rows.len() > 32 { return None; }
    let signs = rows.iter().map(|&row| sign(row)).collect::<Option<Vec<_>>>()?;
    signs.into_iter().try_for_each(|(name, sign)| live.page.point_out(name, sign)).ok()
}

pub(super) fn focus_key(live: &mut super::LivePage, identity: i64, key: &str, repeats: bool) -> Option<()> {
    let at = super::queries::instance(&live.page, identity)?;
    if key.len() > 128 { return None }
    if !live.page.focus_takes_key(at, key)? { return Some(()) }
    let id = loom_runtime::identity::InstanceId(identity as u64);
    let place = live.page.take_tab_place(id);
    live.page.ring(Some(id)).ok()?;
    let time = live.surface.now;
    let keys = [TimedInput { time, event: Control::RepeatsKey }, TimedInput { time, event: Control::Key(key) }, TimedInput { time, event: Control::Focus(None) }];
    live.page.step_inputs(&[], &keys[usize::from(!repeats)..], live.surface, &mut live.metrics, |_, _, _| Tap::default()).ok()?;
    if key != "escape" { live.page.put_back_tab_place(place) }
    Some(())
}

pub(crate) fn dispatch(id: u64, data: Option<&[u8]>) -> super::LoomBridgeAnswer {
    if let Some(command) = data.and_then(|bytes| bytes.strip_prefix(b"LPS1")) {
        return super::state::request(id, command);
    }
    if let Some(record) = data.and_then(|bytes| bytes.strip_prefix(b"LPN1")) {
        return super::answer(id, |guard, _| {
            let input = native_scroll_record(record)?;
            let page = &mut guard.as_mut()?.page;
            let consumed = page.native_scroll(&input).ok()??;
            let report = page.native_report()?;
            if consumed && report.quiet {
                return Some(super::LoomBridgeAnswer::empty(crate::DONE));
            }
            let data = native_scroll_answer(consumed, &report)?;
            Some(super::bytes(|| Some(data)))
        });
    }
    receive(id, Asked::Packet(data.unwrap_or_default()))
}

pub(super) fn receive(id: u64, asked: Asked<'_>) -> super::LoomBridgeAnswer {
    let program = matches!(asked, Asked::Tree(_));
    super::reply(id, |guard, reason| {
        asked.read(|root| {
            let [settings, measurements, context, inputs, replies @ ..] = list(root)? else {
                return None;
            };
            let (wx, wy, mods, report) = match *list(*context)? {
                [wx, wy, mods] => (wx, wy, mods, false),
                [wx, wy, mods, Input::Bool(true)] => (wx, wy, mods, true),
                [wx, wy, mods, Input::Bool(true), handle] => {
                    if !owns_edit(id, guard.as_mut()?, handle) {
                        *reason = super::Reason::Stale;
                        return None;
                    }
                    (wx, wy, mods, true)
                }
                _ => return None,
            };
            let window = point(wx, wy)?;
            let modifiers = integer(mods)?;
            let mut surface = surface(*settings)?;
            if super::keeps_app_words(*settings) {
                super::keep_host_words(&mut surface, guard.as_ref()?.surface);
            }
            let pause = super::loop_pause(*settings)?;
            let rows = list(*inputs)?;
            if rows.is_empty() || rows.len() > 32 {
                return None;
            }
            if let Some([Input::Int(17), question @ ..]) = list(rows[0]) {
                if rows.len() != 1 { return None }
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
                if !super::keeps_app_words(*settings) {
                    live.page.set_loop_pause(pause);
                }
                live.metrics.install(updates, reset, total);
                let asked = modifiers & DOCUMENT_ASKED != 0 || super::code::leaves_key(live, &input);
                live.page.set_host_asked_document(asked);
                if let Some([Input::Int(typing::FOCUS), Input::Null]) = list(rows[0]) {
                    live.selection = None;
                    live.page.mark_text(None, Vec::new());
                }
                let finds = matches!(input, Typed::Find(..));
                let answer = typed_reply(live, input, surface, report);
                live.page.set_host_asked_document(false);
                if finds && answer.as_deref().and_then(|answer| answer.get(4)).is_some_and(|flags| flags & 1 != 0) {
                    live.focus_call = FOCUS_CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                }
                live.drag_revision = None;
                if answer.is_none() {
                    *guard = None;
                }
                return answer;
            }
            let mut events = Vec::with_capacity(rows.len() + 2);
            let mut clicked = false;
            let mut held_escape = false;
            let mut missed = Vec::new();
            let mut press = None;
            let mut show = None;
            let mut topmost = false;
            if let [Input::List(row @ [Input::Int(0), .., Input::List([Input::Bool(keep), Input::List(ids), policy @ ..])]), ..] = rows {
                topmost = match policy { [] => false, [Input::Bool(enabled)] => *enabled, _ => return None };
                press = Some(Input::List(row.split_last()?.1));
                missed = missed_layers(ids)?;
                events.push(TimedInput { time: surface.now, event: Control::HostPress { keeps_focus: *keep } });
            }
            for &row in rows {
                let row = press.take().unwrap_or(row);
                if let Some([Input::Int(30), menu @ ..]) = list(row) {
                    if rows.len() != 1 { return None }
                    show = Some(EditMenuRequest::read(menu)?);
                    continue;
                }
                if let Some(&[Input::Int(control::ESCAPE), target]) = list(row) {
                    if rows.len() != 1 { return None }
                    let page = &mut guard.as_mut()?.page;
                    let next = match target {
                        Input::Null => None,
                        _ => {
                            let id = super::row_ways::rows(page, &[target])?.pop()??;
                            Some(super::queries::instance(page, id.0 as i64)?)
                        }
                    };
                    events.push(TimedInput { time: surface.now, event: Control::Focus(next) });
                    if next.is_some() { events.push(TimedInput { time: surface.now, event: Control::RevealFocus }); }
                    continue;
                }
                if let Some(&[Input::Int(control::REVEAL_FOCUS), way]) = list(row) {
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
                let mut event = match list(row) {
                    Some(&[Input::Int(control::CHECK_HOLD), x, y, Input::Bool(shown), Input::Bool(true)]) => {
                        surface.now = guard.as_ref()?.page.row_hold().map_or(surface.now, |(due, _)| surface.now.max(due));
                        Control::CheckHold { point: point(x, y)?, window_hit: shown, shown }
                    }
                    _ => control(row)?,
                };
                if matches!(event, Control::Key("escape")) && guard.as_ref()?.page.holds_press() {
                    event = Control::CancelPress;
                    held_escape = true;
                }
                clicked |= matches!(event, Control::ClickPress { .. });
                if program && matches!(event, Control::Release { .. } | Control::CheckHold { .. }) {
                    let page = &mut guard.as_mut()?.page;
                    if page.checks_window() {
                        match &mut event {
                            Control::Release { point, window_local, cancelled: false } => *window_local = page.window_press_local(*point).ok()?,
                            Control::CheckHold { point, window_hit, .. } => *window_hit = page.window_press_local(*point).ok()?.is_some(),
                            _ => {}
                        }
                    }
                }
                if let Some(&[Input::Int(control::CANCEL_PRESS), Input::Bool(false)]) = list(row) {
                    events.push(TimedInput { time: surface.now, event: Control::ForgetScrub });
                }
                if let Some(event) = press_handler(event) {
                    events.push(TimedInput { time: surface.now, event });
                }
                if let Some(event) = second_click(&guard.as_ref()?.page, list(row)?) {
                    events.push(TimedInput { time: surface.now, event });
                }
                let turns_back = matches!(list(row), Some([Input::Int(control::KEY), Input::Text("space"), _, Input::Bool(true)]));
                if turns_back || matches!(event, Control::ClickPress { .. } | Control::Key(_)) && modifiers & SHIFT != 0 {
                    events.push(TimedInput { time: surface.now, event: Control::HoldShift });
                }
                if let Some(&[Input::Int(control::PRESS), .., Input::Bool(jumps)]) = list(row) {
                    events.push(TimedInput { time: surface.now, event: if jumps { Control::HoldShift } else { Control::KeepPage } });
                }
                if let Some(&[Input::Int(control::KEY), _, Input::Bool(true), ..]) = list(row) {
                    events.push(TimedInput { time: surface.now, event: Control::RepeatsKey });
                }
                events.push(TimedInput { time: surface.now, event });
                if rows.len() == 1 && let Control::MovePress { point, .. } = event && let Some(event) = hover_of_held_move(&guard.as_ref()?.page, point) {
                    events.push(TimedInput { time: surface.now, event });
                }
                if rows.len() == 1 && matches!(event, Control::Traverse { .. }) {
                    events.push(TimedInput { time: surface.now, event: Control::RevealFocus });
                }
            }
            let updates = Measurements::new(*measurements)?;
            let live = guard.as_mut()?;
            let prior = live.page.revision().ok()?;
            let before = live.page.snapshot().ok()?.session.revision();
            let reset = surface.resources != live.surface.resources;
            let total = live.metrics.size_with(&updates, reset)?;
            live.library.replace(library::Replies::read(replies)?)?;
            if !super::keeps_app_words(*settings) {
                live.page.set_loop_pause(pause);
            }
            live.metrics.install(updates, reset, total);
            if events.iter().any(|input| matches!(input.event, Control::Traverse { .. })) {
                live.page.set_typing_system(SYSTEM);
            }
            live.page.miss_layers(missed);
            let mut moved = None;
            if let Some(menu) = show {
                live.surface = surface;
                menu.open(id, live)?;
            }
            let under_menu = live.page.edit_menu_holds_input();
            let overheard = events.iter().any(|input| matches!(input.event, Control::Overheard(true)));
            let is_release = |input: &&TimedInput<'_>| matches!(input.event, Control::Release { .. });
            for input in events.iter().filter(|input| !is_release(input) && !under_menu && !overheard) {
                if let Some(edit) = follow_press(live, &input.event, surface, modifiers) {
                    moved = Some(edit);
                }
            }
            let mut looks = Vec::new();
            let mut panels = Vec::new();
            let mut consumed = held_escape;
            let mut row_took_press = false;
            let mut changed = false;
            live.page.set_keeps_hovered(true);
            live.page.set_looks_again(true);
            live.page.keep_measured_changes(!report);
            let mut retry = false;
            let shown = events.iter().any(|input| matches!(input.event, Control::Wheel { .. })).then(|| field_room(&live.page)).flatten();
            let turns_field = live.page.offer_field_wheel(shown);
            let held = live.page.holds_live_scroll();
            if program && !overheard {
                live.metrics.pointer_hit = live.hosted_press(&events);
            }
            if clicked && !overheard { live.prepare_selection(); }
            let mut scene = Vec::new();
            for input in events.iter().filter(|_| program && !under_menu && !overheard) {
                scene.extend(scene_input_of(&mut live.page, input.event)?);
            }
            changed |= !scene.is_empty();
            let args = scene_args(&scene);
            let handlers = scene_handlers(&scene, &args);
            let revision = loop {
                let tap = |_, local: Option<Point>, _| Tap { local: local.unwrap_or_default(), window, modifiers };
                let result = if retry {
                    live.page.retry_hover(events[0], surface, &mut live.metrics, tap)
                } else {
                    live.page.step_inputs(&handlers, &events, surface, &mut live.metrics, tap)
                };
                let Ok((snap, changes)) = result else {
                    *guard = None;
                    return None;
                };
                if live.metrics.missing {
                    *guard = None;
                    return None;
                }
                live.surface = surface;
                consumed |= changes.contains(&Change::Consumed)
                    || events.iter().any(|input| matches!(input.event, Control::Traverse { .. }))
                        && changes.iter().any(|change| matches!(change, Change::Focus(Some(_))))
                    || surface.host_row_tracks
                        && events.iter().any(|input| matches!(input.event, Control::Key(_)))
                        && changes.iter().any(|change| matches!(change, Change::Activate { .. } | Change::Pick { .. } | Change::Adjust { .. }));
                row_took_press = snap.layout.row_took_click && clicked;
                if row_took_press {
                    live.pressed_search = None;
                }
                changed |= prior != snap.revision || !snap.session.effects().is_empty();
                if changed {
                    super::selection::check(&mut live.selection, &snap, &live.metrics);
                }
                if live.metrics.hosted.is_some() {
                    let by_key = events.iter().any(|input| matches!(input.event, Control::Key(_)));
                    live.activation = changes.iter().rev().find_map(|change| {
                        let (Change::Activate { instance, .. } | Change::Pick { instance, .. }) = *change else { return None };
                        let target = snap.session.instances().get(instance as usize)?;
                        Some((target.identity.0, target.node.0))
                    });
                    live.key_calls = changes.iter().filter(|_| by_key).filter_map(|change| super::swipes::key_call(snap.session, change)).collect();
                }
                panels.clear();
                looks.extend(changes.iter().filter_map(|change| match *change {
                    Change::PanelPlacement {
                        identity,
                        transform,
                    } => {
                        panels.push((identity, transform));
                        None
                    }
                    Change::Focus(i) => Some((0, i)),
                    Change::PressLook(i) => Some((1, i)),
                    Change::HoverColor(i) => Some((2, i)),
                    Change::HoverContent(i) => Some((3, i)),
                    _ => None,
                }));
                if retry || !changes.contains(&Change::SearchHoverAgain)
                    || !matches!(events.as_slice(), [TimedInput { event: Control::Hover { content_changed: true, .. }, .. }])
                {
                    break snap.revision;
                }
                retry = true;
            };
            live.metrics.pointer_hit = None;
            let revision = if turns_field && live.page.take_field_wheel(shown, surface, &mut live.metrics).ok()? {
                changed = true;
                live.page.snapshot().ok()?.revision
            } else {
                revision
            };
            changed |= held && !live.page.holds_live_scroll();
            live.page.keep_measured_changes(false);
            live.page.miss_layers(Vec::new());
            for input in events.iter().filter(is_release).filter(|_| !under_menu) {
                if let Some(edit) = follow_press(live, &input.event, surface, modifiers) {
                    moved = Some(edit);
                } else if live.page.pending_token_field().is_some() {
                    if let Some(edit) = pick_token(live, surface, report)? {
                        moved = Some(edit);
                    }
                } else {
                    continue;
                }
                changed |= live.page.revision().ok()? != revision || !live.page.snapshot().ok()?.session.effects().is_empty();
            }
            if topmost {
                live.page.check_press_target(false, true);
            }
            let mut w = frame::Writer(Vec::with_capacity(10 + 5 * looks.len()));
            w.put(b"LPU1")?;
            let turned = live.page.take_user_turned() && program && events.iter().any(|input| matches!(input.event, Control::Wheel { .. }));
            w.byte(u8::from(consumed) | u8::from(row_took_press) << 2 | u8::from(turned) << 3)?;
            let looks_changed = looks.iter().any(|(tag, _)| *tag == 0);
            w.count(looks.len())?;
            for (tag, instance) in looks {
                w.byte(tag)?;
                w.u32(instance.unwrap_or(u32::MAX))?;
            }
            if let Some(answer) = moved {
                live.drag_revision = None;
                w.byte(2)?;
                w.put(&answer[4..])?;
            } else if let Some(text) = new_drag_offer(live, revision) {
                w.byte(3)?;
                w.string(&text)?;
            }
            live.select_text(&events, modifiers, &mut w)?;
            if changed && live.metrics.hosted.is_some() {
                w.byte(1)?;
            } else if changed {
                live.page.ensure_display().ok()?;
                w.put(&frame::encode(live.page.snapshot().ok()?)?)?;
            }
            if looks_changed { track_editor(live); }
            if report {
                let mut end = w.0.len();
                if !panels.is_empty() {
                    end |= 1 << 31;
                    w.placements(&panels)?;
                }
                if changed {
                    w = frame::Writer(super::state::outcome(live, before, w)?);
                }
                w.count(end)?;
            } else if events
                .iter()
                .any(|input| matches!(input.event, Control::Wheel { .. }))
            {
                live.scrolls.wheel_panels = panels;
            }
            chosen(&mut live.page, w.0)
        })
    })
}

pub(super) fn field_speech(snapshot: &loom_runtime::page::Snapshot<'_, '_>, node: &loom_runtime::access::AccessNode) -> Option<loom_runtime::controls::field_speech::FieldSpeech> {
    use loom_runtime::controls::field_speech::FieldSpeech;
    let field = loom_runtime::access::spoken_field(snapshot.session, snapshot.layout, node).ok()??;
    let identity = snapshot.session.instances().get(node.instance as usize)?.identity;
    TYPING.get().and_then(|host| (host.speech)(snapshot.layout, identity, &field))
        .or_else(|| FieldSpeech::unseen(&field.edit, field.is_edited, dictionary))
}

pub(super) fn write_speech(w: &mut frame::Writer, snapshot: &loom_runtime::page::Snapshot<'_, '_>, node: &loom_runtime::access::AccessNode) -> Option<loom_text_tools::FieldTextRuns> {
    let speech = field_speech(snapshot, node)?;
    let start = w.0.len();
    w.u32(0)?;
    crate::text_tools::write_field_runs(&mut w.0, &speech.runs)?;
    let length = u32::try_from(w.0.len().checked_sub(start + 4)?).ok()?;
    w.0[start..start + 4].copy_from_slice(&length.to_le_bytes());
    w.byte(u8::from(speech.selection.is_some()))?;
    if let Some(selected) = speech.selection {
        for position in [selected.anchor, selected.caret] {
            w.count(position.run)?;
            w.count(position.character)?;
        }
        w.count(speech.lines.len())?;
        for line in speech.lines {
            w.byte(u8::from(line.is_some()))?;
            if let Some(line) = line {
                let f = line.frame;
                w.floats(&[f.x, f.y, f.width, f.height])?;
                w.count(line.characters.len())?;
                for character in line.characters { w.floats(&[character.x, character.width])?; }
            }
        }
    }
    Some(speech.runs)
}

fn type_spoken(live: &mut super::LivePage, input: Typed<'_>, surface: Surface) -> Option<()> {
    let rules = field_rules(TYPING.get());
    let outcome = live.page.continue_edit(input, &rules, &Rows::default(), SYSTEM, surface, &mut live.metrics, true).ok()?;
    if live.metrics.missing { return None; }
    track_editor(live);
    live.page.perform_entry_reports(&outcome, surface, &mut live.metrics).ok()
}

fn edit_spoken(live: &mut super::LivePage, identity: loom_runtime::identity::InstanceId, part: u32, change: Option<&str>, selection: Option<([usize; 2], bool)>) -> Option<()> {
    let surface = live.surface;
    live.page.with_session(|session| session.step(&[])).ok()?;
    if live.page.field_edit().is_some_and(|edit| edit.marked().is_some()) {
        if selection.is_some() { return None; }
        if live.page.focused_identity() != Some(identity) || change.is_some() {
            type_spoken(live, Typed::Unmark, surface)?;
        }
    }
    if !live.page.focus_spoken(identity, part, surface, &mut live.metrics).ok()? { return None; }
    track_editor(live);
    if live.page.entry_frame().is_some() {
        if let Some(text) = change {
            let at = live.page.snapshot().ok()?.layout.mounted_instance(identity)?;
            let outcome = loom_runtime::controls::typing::Outcome {
                reports: vec![(at as usize, Report::Entry(Action::Text("set", text)))],
                ..Default::default()
            };
            live.page.perform_entry_reports(&outcome, surface, &mut live.metrics).ok()?;
        }
        return Some(());
    }
    if part != 0 { return Some(()) }
    if live.page.field_edit().is_none() { type_spoken(live, Typed::Unmark, surface)?; }
    if live.page.focused_identity() != Some(identity) { return None; }
    if let Some(text) = change {
        let snapshot = live.page.snapshot().ok()?;
        let at = snapshot.layout.mounted_instance(identity)?;
        let line;
        let text = if snapshot.session.instances().get(at as usize)?.kind == loom_runtime::layout::tree::Kind::SearchField as u8 {
            line = loom_runtime::controls::text_drag::flattened(text);
            line.as_ref()
        } else { text };
        let end = live.page.field_edit()?.length();
        type_spoken(live, Typed::Replace { range: [0, end], text, marked: None }, surface)?;
    } else if let Some((range, upstream)) = selection {
        let select = if upstream { Typed::SelectUpstream(range) } else { Typed::Select(range) };
        type_spoken(live, select, surface)?;
        let edit = live.page.field_edit()?;
        let (chosen, rules) = ([edit.anchor(), edit.caret()], field_rules(TYPING.get()));
        let [anchor, caret] = chosen.map(|unit| edit.grapheme_boundary(&rules, unit, false));
        let whole = [anchor.ok()?, caret.ok()?];
        if whole != chosen {
            type_spoken(live, Typed::Select(whole), surface)?;
        }
    }
    Some(())
}

fn act_spoken(live: &mut super::LivePage, part: u32, mode: u32, args: &[Input<'_>], series: &mut Option<SpokenSeries>) -> Option<bool> {
    use loom_runtime::{access::{Allowed, Role, ToldRole}, identity::InstanceId, layout::tree::Kind, page::AccessAction as Act};
    let &[Input::Int(id), Input::Bool(sensitive), request, ref rest @ ..] = args else { return None };
    let identity = InstanceId(id as u64);
    let at = live.page.snapshot().ok()?.layout.mounted_instance(identity)?;
    let asker = live.metrics.hosted.as_ref().map(|host| host.asker);
    let (recited, shown) = (live.recited.clone(), live.hosted_texts.clone());
    let host = super::Spoken(sensitive, asker.as_ref(), (!recited.is_empty()).then_some((0, recited.as_slice())), Some(&shown), false);
    let mut offered = None;
    let mut moved = false;
    let mut editable = false;
    if mode == 15 || mode == 16 {
        if !rest.is_empty() || mode == 15 && part != 0 { return None; }
        let mut nodes = live.page.spoken_nodes(&host).ok()?;
        let row = nodes.iter().position(|node| node.instance == at && node.role != Role::ScrollBar)?;
        let snapshot = live.page.snapshot().ok()?;
        let action = if mode == 15 {
            let commands = super::command_list(&snapshot, at, true)?;
            let action = commands.get(integer::<usize>(request)?)?.2;
            offered = Some(commands);
            action
        } else {
            let node = &nodes[row];
            let kind = Kind::from_code(snapshot.session.instances().get(at as usize)?.kind)?;
            let inline = kind == Kind::Text && part > 0 && node.link.is_none() && matches!(node.role, Role::Group | Role::StaticText | Role::Button);
            let allowed = Allowed::for_item(snapshot.session, at, node.focused, inline || node.link.is_some()).ok()?;
            match integer::<u32>(request)? {
                0 if inline && allowed.has(Allowed::PRESS) => match shown.get(&at) {
                    Some(text) => {
                        nodes[row].link = Some(text.links.get(part as usize - 1)?.1.clone());
                        Act::Press
                    }
                    None => Act::Link(part - 1),
                },
                0 if kind == Kind::Segments && allowed.has(Allowed::PRESS) => Act::Segment(part),
                0 if part == 0 && allowed.has(Allowed::PRESS) => Act::Press,
                2 if part == 0 && allowed.has(Allowed::ADJUST) => Act::Increment,
                3 if part == 0 && allowed.has(Allowed::ADJUST) => Act::Decrement,
                4 if kind == Kind::CodeField && node.enabled && allowed.has(Allowed::FOCUS) => {
                    drop(snapshot);
                    edit_spoken(live, identity, part, None, None)?;
                    return Some(false);
                }
                _ => return None,
            }
        };
        moved = matches!(action, Act::MoveBack | Act::MoveForward);
        live.page.act_on_told(nodes, row, action, live.surface.now, &mut live.metrics).ok()?.then_some(())?;
    } else {
        let &[value, given, x, y, width, height, now] = rest else { return None };
        let requested = integer::<u32>(request)?;
        let (choice, given) = match given {
            Input::List(offers) if requested == 7 => {
                let n = scalar(value).filter(|n| *n >= 0. && n.fract() == 0.)? as usize;
                (Some(n), *offers.get(n)?)
            }
            given => (None, given),
        };
        let (swipe, text) = match given {
            Input::Text(text) => (None, text),
            Input::List(&[Input::Text(id), Input::Text(text)]) => (Some(id), text),
            _ => return None,
        };
        let area = Frame { x: scalar(x)?, y: scalar(y)?, width: scalar(width)?, height: scalar(height)? };
        let (mut nodes, rows) = live.page.told_nodes(&host, area, &mut live.metrics, Some(at)).ok()??;
        let mut candidates = rows.iter().filter(|item| item.part == part && item.media.is_none());
        let item = candidates.next()?;
        if candidates.next().is_some() { return None; }
        let snapshot = live.page.snapshot().ok()?;
        let kind = Kind::from_code(snapshot.session.instances().get(at as usize)?.kind)?;
        let token = kind == Kind::TokenField && item.role == ToldRole::Button;
        let token_index = || rows.iter().filter(|r| r.role == ToldRole::Button).position(|r| r.part == part)?.try_into().ok();
        let row = nodes.iter().position(|n| (n.role == Role::ScrollBar) == item.scroll.is_some() && (n.role == Role::Tokens) == token)?;
        let allowed = |right| item.is_enabled && item.allowed.has(right);
        let segment = kind == Kind::Segments && item.role == ToldRole::RadioButton;
        editable = requested == 5;
        let mut text_phase = None;
        if let Some(hit) = &item.text_action {
            let phase = match requested {
                0 if allowed(Allowed::PRESS) => Some("tap"),
                1 if allowed(Allowed::MENU) => Some("menu"),
                6 => None,
                _ => return None,
            };
            text_phase = phase.map(|phase| (hit, phase));
        }
        if let Some((hit, phase)) = text_phase {
            drop(snapshot);
            live.page.perform_text_action(hit, phase, &mut live.metrics).ok()?.then_some(())?;
        } else {
            let action = match requested {
                0 if item.allowed.has(Allowed::PRESS) => {
                    if segment { Some(Act::Segment(part)) }
                    else if token { Some(Act::Token(token_index()?)) }
                    else if kind == Kind::SearchField {
                        drop(snapshot);
                        edit_spoken(live, identity, part, None, None)?;
                        None
                    } else { Some(Act::Press) }
                }
                1 if item.allowed.has(Allowed::MENU) => Some(Act::Menu(segment.then_some(part as usize))),
                direction @ (2 | 3) if allowed(Allowed::ADJUST) => {
                    if kind == Kind::TimePicker { Some(Act::StepField(part.checked_sub(1)?, direction == 2)) }
                    else if direction == 2 { Some(Act::Increment) } else { Some(Act::Decrement) }
                }
                4 if allowed(Allowed::FOCUS) => {
                    drop(snapshot);
                    edit_spoken(live, identity, part, None, None)?;
                    None
                }
                5 if allowed(Allowed::EDIT) => match (kind, item.role) {
                    (_, ToldRole::ScrollBar) => Some(Act::ScrollTo(scalar(value)?)),
                    (Kind::TimePicker, _) => Some(Act::SetField(part.checked_sub(1)?, scalar(value)?)),
                    (Kind::Slider | Kind::StepSlider, _) => Some(Act::SetSlider(scalar(value)?)),
                    _ if !item.secret => {
                        drop(snapshot);
                        edit_spoken(live, identity, part, Some(text), None)?;
                        None
                    }
                    _ => return None,
                },
                6 if token && item.allowed.has(Allowed::REVEAL) => Some(Act::Reveal(Some(token_index()?))),
                6 if item.allowed.has(Allowed::REVEAL) => {
                    let linked = part > 0 && item.link.is_some();
                    Some(Act::Reveal(if linked { Some(part - 1) } else { segment.then_some(part) }))
                }
                7 => {
                    let n = choice?;
                    if item.actions.get(n).is_none_or(|(name, id)| name != text || id.as_deref() != swipe) { return None }
                    let commands = super::command_list(&snapshot, at, false)?;
                    let action = commands.get(n)?.2;
                    offered = Some(commands);
                    Some(action)
                }
                8 if allowed(Allowed::FOCUS) && !item.secret => {
                    let speech = field_speech(&snapshot, &nodes[row])?;
                    let mut parts = text.split_whitespace();
                    let runs = live.told_runs.iter().find(|(field, _)| *field == at).map_or(&speech.runs, |(_, runs)| runs);
                    let mut position = || runs.offset(loom_text_tools::Position {
                        run: parts.next()?.parse().ok()?,
                        character: parts.next()?.parse().ok()?,
                    });
                    let (anchor, _) = position()?;
                    let (caret, line) = position()?;
                    let upstream = runs.position(caret, Some(line)) != runs.position(caret, None);
                    if parts.next().is_some() { return None }
                    drop(snapshot);
                    edit_spoken(live, identity, part, None, Some(([anchor, caret], upstream)))?;
                    None
                }
                _ => return None,
            };
            if let Some(action) = action {
                if item.link.is_some() { nodes[row].link.clone_from(&item.link); }
                moved = matches!(action, Act::MoveBack | Act::MoveForward);
                live.page.act_on_told(nodes, row, action, scalar(now)?, &mut live.metrics).ok()?.then_some(())?;
                if matches!(action, Act::Token(_)) && live.page.focused_identity() == Some(identity) && live.page.field_edit().is_none() {
                    typed_reply(live, Typed::Unmark, live.surface, true)?;
                }
            }
        }
    }
    let after = live.page.snapshot().ok()?;
    let kept = !moved
        && after.layout.mounted_instance(identity) == Some(at)
        && offered.is_none_or(|commands| super::command_list(&after, at, mode == 15).as_ref() == Some(&commands));
    if !kept {
        *series = None;
    }
    Some(kept && !editable)
}

#[derive(Clone, Copy, PartialEq)]
enum SpokenSeries {
    Adjust(i64, u32),
    Named(i64, u32),
    Commands(i64),
    Unchanged,
}

impl SpokenSeries {
    fn requested(live: &super::LivePage, mode: u32, part: u32, args: &[Input<'_>]) -> Option<Self> {
        use loom_runtime::{identity::InstanceId, layout::tree::Kind};
        match (mode, args) {
            (14 | 16, [Input::Int(id), _, Input::Int(2 | 3), ..]) => {
                let time = live.page.snapshot().ok().and_then(|snap| {
                    let at = snap.layout.mounted_instance(InstanceId(*id as u64))?;
                    Kind::from_code(snap.session.instances().get(at as usize)?.kind)
                }) == Some(Kind::TimePicker);
                Some(Self::Adjust(*id, if time { 0 } else { part }))
            }
            (14, [Input::Int(id), _, Input::Int(7), ..]) => Some(Self::Named(*id, part)),
            (15, [Input::Int(id), ..]) => Some(Self::Commands(*id)),
            _ => None,
        }
    }
}

pub(super) struct SpokenStep {
    read: u64,
    reached: u64,
    session: u64,
    series: SpokenSeries,
    sensitive: bool,
}

pub(crate) fn accessibility_action(
    id: u64,
    revision: u64,
    row: u32,
    action: u32,
    data: Option<&[u8]>,
) -> super::LoomBridgeAnswer {
    act_on_page(id, revision, row, action, data.map(Asked::Packet))
}

pub(super) fn act_on_page(id: u64, revision: u64, row: u32, action: u32, data: Option<Asked<'_>>) -> super::LoomBridgeAnswer {
    use loom_runtime::page::AccessAction;
    super::reply(id, |guard, reason| {
        let live = guard.as_mut()?;
        let current = live.page.revision().ok()?;
        if current != revision && !matches!(action, 14..=16) {
            *reason = super::Reason::Stale;
            return None;
        }
        if matches!(action, 14..=16) {
            let before = live.page.snapshot().ok()?.session.revision();
            let (series, unchanged, sensitive) = data?.read(|root| {
                let args = list(root)?;
                let [_, Input::Bool(sensitive), ..] = args else { return None };
                let mut series = SpokenSeries::requested(live, action, row, args);
                let only_moved = action == 14 && live.told == Some((revision, before, *sensitive));
                let changed = [live.told, live.spoken_acts.as_ref().map(|acts| acts.0)].into_iter().flatten()
                    .any(|(read, session, _)| read == revision && session != before);
                let continued = if revision == current && !changed || only_moved {
                    None
                } else {
                    match live.spoken_step.as_ref() {
                        Some(step) if step.read == revision && step.session == before && step.sensitive == *sensitive
                            && (step.series == SpokenSeries::Unchanged || step.reached == current && Some(step.series) == series) => Some(step.series),
                        _ => {
                            *reason = super::Reason::Stale;
                            return None;
                        }
                    }
                };
                let Some(kept) = act_spoken(live, row, action, args, &mut series) else {
                    if revision != current && !live.metrics.missing {
                        *reason = super::Reason::Stale;
                    }
                    return None;
                };
                let unchanged = kept && matches!(continued, None | Some(SpokenSeries::Unchanged));
                Some((series, unchanged, *sensitive))
            })?;
            if live.metrics.missing { return None; }
            track_editor(live);
            let unanswered = if live.is_led_by_host() { live.page.take_unhandled_link() } else { None };
            let snap = live.page.snapshot().ok()?;
            super::selection::check(&mut live.selection, &snap, &live.metrics);
            let mut out = frame::Writer(super::state::outcome(live, before, frame::Writer(Vec::new()))?);
            if action == 14 { out.string(unanswered.as_deref().unwrap_or_default())?; }
            live.told = None;
            let snap = live.page.snapshot().ok()?;
            let same_state = (0..snap.session.state().len()).all(|i| {
                snap.session.slot_revision(loom_runtime::model::SlotId(i as u32)).is_some_and(|rev| rev <= before)
            });
            let next = if unchanged && same_state { Some(SpokenSeries::Unchanged) } else { series };
            live.spoken_step = next.map(|series| SpokenStep { read: revision, reached: snap.revision, session: snap.session.revision(), series, sensitive });
            return Some(out.0);
        }
        let (action, tap) = data?.read(|root| match (action, list(root)?) {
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
pub(crate) mod tests {
    mod code_finished {
        include!("code_finished_tests.rs");
    }
    mod desktop_search {
        include!("desktop_search_tests.rs");
    }

    mod field_affix {
        include!("field_affix_tests.rs");
    }

    mod field_limit_event {
        include!("field_limit_event_tests.rs");
    }

    mod field_submit_key {
        include!("field_submit_key_tests.rs");
    }

    mod field_spelling {
        include!("field_spelling_tests.rs");
    }

    mod field_spoken {
        include!("field_speech_tests.rs");
    }

    mod field_undo {
        include!("field_undo_tests.rs");
    }

    use super::*;
    use loom_runtime::model::Frame;
    use crate::page::{Output, accessibility, motion_tests::{test_document, test_page}, perform};
    use loom_runtime::access::Role;

    pub(crate) fn written(values: &[Input<'_>]) -> Vec<u8> {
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
    fn hosted_scroll_offsets_after_a_lift_match_swift() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let mut lines = include_str!("../../../runtime/tests/fixtures/scroll-edge.txt").lines();
        let code = lines.next().unwrap();
        let document: Vec<_> = (0..code.len()).step_by(2).map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap()).collect();
        let mut counts = [(0, 0); 2];
        for line in lines {
            let [rtl, steps, expected] = line.split('|').collect::<Vec<_>>()[..] else { panic!("{line}") };
            // These Swift scripts end the pull explicitly. A held edge without a lift
            // times out after 2 seconds on Linux, but after 250 ms on the Mac.
            let last = steps.rsplit(';').map(|s| s.split_whitespace().next().unwrap())
                .find(|kind| matches!(*kind, "lift" | "end" | "pull" | "turn" | "cancel"));
            if !matches!(last, Some("lift" | "end")) {
                continue;
            }
            let rtl: bool = rtl.parse().unwrap();
            let expected = match expected.split_once(" or on Linux and Windows ") {
                Some((_, desktop)) if cfg!(any(target_os = "linux", target_os = "windows")) => desktop,
                Some((mac, _)) => mac,
                None => expected,
            };
            let count = &mut counts[usize::from(rtl)];
            count.0 += 1;
            let flags = if rtl { 2 } else { 0 };
            let id = crate::page::host::tests::hosted_surface(&document, 0, flags);
            let surface = |now| [Int(400), Int(300), Double(now), Int(1), Int(1), Int(flags), Null, Int(0)];
            let advance = |now, events: &[Input<'_>]| {
                let packet = [List(&surface(now)), List(&[]), List(events), List(&[])];
                let data = [b"LPI1", &written(&packet)[..]].concat();
                assert_eq!(crate::page::step(id, Some(&data), Output::Advance).state, crate::DONE);
            };
            let mut now = 1.;
            assert_eq!(steps.split(';').count(), expected.split(';').count(), "{line}");
            for (i, (action, offsets)) in steps.split(';').zip(expected.split(';')).enumerate() {
                count.1 += 1;
                now += 0.016;
                advance(now, &[]);
                let words: Vec<_> = action.split_whitespace().collect();
                let n = |j: usize| words[j].parse::<f64>().unwrap();
                match words[0] {
                    "wait" => {
                        now += n(1);
                        advance(now, &[]);
                    }
                    "grow" => advance(now, &[List(&[Int(1), Text("grow"), List(&[Int(words[1].parse().unwrap())])])]),
                    kind => {
                        let (x, y) = if kind == "lift" { (0., 0.) } else {
                            let col = n(1) % 4.;
                            let x = if rtl { 3. - col } else { col };
                            (x * 100. + n(2), (n(1) / 4.).floor() * 150. + n(3))
                        };
                        let (dx, dy, phase, momentum) = match kind {
                            "pull" => (n(4), n(5), 4, 0),
                            "end" => (n(4), n(5), 8, 0),
                            "lift" => (0., 0., 8, 0),
                            "glide" => (n(4), n(5), 0, 4),
                            "notch" => (0., n(4), 0, 0),
                            _ => panic!("{action}"),
                        };
                        let wheel = [
                            Int(3), Double(x), Double(y), Double(dx), Double(dy), Int(phase),
                            Int(momentum), Bool(kind != "notch"), Int(0), Bool(true),
                        ];
                        hosted_input(id, &surface(now), x, y, &[List(&wheel)]).unwrap();
                    }
                }
                // scroll-edge.loom has two horizontal strips after the first three vertical lists.
                let scrolls = wheel_scrolls(id);
                assert_eq!(scrolls.len(), 9);
                let mut expected = offsets.split_whitespace();
                for (j, [x, y, ..]) in scrolls.into_iter().enumerate() {
                    let actual = if matches!(j, 3 | 4) { x } else { y };
                    let value: f64 = expected.next().unwrap().parse().unwrap();
                    assert!((actual - value).abs() < 1e-6, "rtl {rtl}, {steps}, step {i}, scroll {j}: {actual} vs {value}");
                }
                assert!(expected.next().is_none());
            }
            assert!(crate::free(id));
        }
        assert_eq!(counts, [(47, 523); 2]);
    }

    #[test]
    fn hosted_wheel_lifts_over_titles_match_swift() {
        let code = include_str!("../../../runtime/tests/fixtures/title-wheel.txt").trim();
        let cases = include_str!("../../../runtime/tests/fixtures/title-lift.txt").lines();
        assert_eq!(replay_wheels(code, cases, WheelTrace::Titles), [(8, 52, 0); 2]);
    }

    #[test]
    fn hosted_swipe_lifts_and_cancellations_match_swift() {
        let mut cases = include_str!("../../../runtime/tests/fixtures/swipe-lift.txt").lines();
        let code = cases.next().unwrap();
        assert_eq!(replay_wheels(code, cases, WheelTrace::Swipes), [(10, 41, 0); 2]);
    }

    #[test]
    fn a_cancelled_scroll_has_no_glide_owner() {
        use Input::{Bool, Double, Int, List, Null};

        let document = test_document(r#"
            state gone = false
            on remove() { gone = true }
            ScrollView { List(spacing: 0) { for row in range(gone ? 0 : 20) key row {
                Rect().frame(height: 50).fillWidth().id("row" + str(row)).onTap { emit("tap", row) }
                    .reveal(leading: [["id": "read", "title": "Read"]],
                            trailing: [["id": "pin", "title": "Pin"], ["id": "archive", "title": "Archive", "color": .red]]) { emit("swipe", row, action) }
            } } }
        "#);
        let id = crate::page::host::tests::hosted_surface(&document, 0, 0);
        let surface = [Int(300), Int(200), Double(0.), Int(1), Int(1), Int(0), Null, Int(0)];
        let turn = |dy, phase, momentum| {
            let input = [
                Int(3), Int(150), Int(25), Int(0), Double(dy), Int(phase), Int(momentum),
                Bool(true), Int(0), Bool(true),
            ];
            hosted_input(id, &surface, 150., 25., &[List(&input)]).unwrap()
        };
        turn(-30., 0, 0);
        assert_eq!(wheel_scrolls(id)[0][1], 30.);
        turn(0., 16, 0);
        let glide = turn(-10., 0, 4);
        assert_eq!(glide.strip_prefix(b"LPU1").unwrap()[0], 0);
        assert_eq!(wheel_scrolls(id)[0][1], 30.);
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_wheel_glides_match_swift() {
        let mut cases = include_str!("../../../runtime/tests/fixtures/wheel-glide.txt").lines();
        let code = cases.next().unwrap();
        assert_eq!(replay_wheels(code, cases, WheelTrace::Glides), [(28, 243, 87); 2]);
    }

    struct JumpFrame {
        first: (usize, f64),
        second: Option<(usize, f64)>,
        touch: Option<bool>,
        momentum: Option<bool>,
    }

    enum JumpControl {
        WithoutFlick,
        WithoutJump,
    }

    fn replay_jump(recording: &str, control: JumpControl) -> (usize, Vec<JumpFrame>, Vec<JumpFrame>) {
        use crate::page::{host, open_hosted, request_scroll, step};
        use Input::{Bool, Double, Int, List, Null, Text};
        use loom_compiler::{Record, Value, json::parse};
        use loom_runtime::controls::paging::Fling;

        extern "C" fn no_text(_: u64, _: u32, _: u64, _: usize) {}

        fn at(event: &Record) -> f64 {
            event.get("at").unwrap().as_double().unwrap()
        }

        fn play(page: &Record, events: &[&Record], frames: usize, lists: usize) -> Vec<JumpFrame> {
            let [width, height] = ["width", "height"].map(|side| page.get(side).unwrap().as_double().unwrap());
            let source = page.get("loom").unwrap().as_list().unwrap();
            let document =
                test_document(&source.iter().map(|line| line.as_str().unwrap()).collect::<Vec<_>>().join("\n"));
            let heights = page.get("heights").unwrap().as_list().unwrap();
            let rows: Vec<_> = (0..page.get("rows").unwrap().as_int().unwrap())
                .map(|id| {
                    let height = heights[id as usize % heights.len()].as_int().unwrap();
                    [("id", Int(id)), ("height", Int(height)), ("color", Text("#000000"))]
                })
                .collect();
            let items: Vec<_> = rows.iter().map(|row| Input::Record(row)).collect();
            let surface = |now| [Double(width), Double(height), Double(now), Int(1), Int(1), Int(0), Null, Int(0)];
            let start = 1000.;
            let slots = [List(&[Int(0), List(&items)])];
            let mut opening = frame::Writer(b"LPI1".to_vec());
            let config = [List(&surface(start)), List(&[]), List(&slots), Input::Record(&[]), Null];
            library::input(&mut opening, List(&config)).unwrap();

            let page = open_hosted(Some(&document), 2, Some(&opening.0), host::Asker::new(0, no_text));
            assert_eq!(page.state, crate::DONE);
            let id = page.id;
            let (x, y) = (width / 2., height / 2.);
            let advance = |now| {
                let fields = [List(&surface(now)), List(&[]), List(&[]), List(&[])];
                let packet = [b"LPI1", &written(&fields)[..]].concat();
                assert_eq!(step(id, Some(&packet), Output::Advance).state, crate::DONE);
            };
            let send = |now, x, y, events: &[Input<'_>]| {
                let reply = hosted_input(id, &surface(now), x, y, events).unwrap();
                let consumed = reply.strip_prefix(b"LPU1").unwrap()[0] != 0;
                let mut changes = &reply[5..];
                let looks = count(&mut changes);
                (consumed, changes.len() > 5 * looks)
            };
            let bounces = List(&[Int(23), Bool(true)]);
            let rests = List(&[Int(24), Bool(false)]);
            let wheel = |now, dy, phase, momentum, speed| {
                let rules = List(&[Int(9), Bool(true), Bool(false)]);
                let velocity = List(&[Int(22), Int(0), Double(speed)]);
                let (px, py, dy) = (Double(x), Double(y), Double(dy));
                let (phase, momentum) = (Int(phase), Int(momentum));
                let turn = List(&[Int(3), px, py, Int(0), dy, phase, momentum, Bool(true), Int(0), Bool(false)]);
                if speed == 0. {
                    send(now, x, y, &[rules, rests, bounces, turn])
                } else {
                    send(now, x, y, &[rules, rests, bounces, velocity, turn])
                }
            };
            let mut fling = Fling::default();
            let mut wheel_frame = false;
            let mut positions = Vec::new();
            let mut pending = events;
            for frame in 0..=frames {
                let time = frame as f64 / 60.;
                let mut touch = None;
                while let Some((&event, rest)) = pending.split_first() {
                    if at(event) >= time - 0.001 {
                        break;
                    }
                    pending = rest;
                    let now = start + at(event);
                    let text = |key| event.get(key).and_then(Value::as_str);
                    match (text("kind").unwrap(), text("phase")) {
                        ("jump", _) => {
                            let target = text("target").unwrap();
                            let request = match text("edge") {
                                Some(edge) => crate::scroll::request(target, 0, edge, 0., false, f64::NAN),
                                None => crate::scroll::request(target, 4, "", 1., false, f64::NAN),
                            };
                            assert!(request_scroll(id, request.unwrap(), None, true).unwrap().taken);
                            advance(now);
                        }
                        ("touch", Some("ended")) => {
                            wheel_frame = true;
                            let before = wheel_scrolls(id);
                            let (consumed, moved) = wheel(now, 0., 8, 0, -fling.velocity(now).y);
                            touch = Some(consumed);
                            let after = wheel_scrolls(id);
                            assert_eq!(before.len(), lists);
                            let turned = moved && before.iter().zip(&after).any(|(a, b)| a[..2] != b[..2]);
                            let pulled = wheel_scroll_pulled(after, lists);
                            if consumed || turned || pulled {
                                fling.stop();
                            } else {
                                fling.start(now, 1.);
                            }
                        }
                        ("touch", Some("began" | "changed")) => {
                            wheel_frame = true;
                            let dy = -event.get("by").unwrap().as_double().unwrap();
                            fling.track(Point { x: 0., y: dy }, now);
                            touch = Some(wheel(now, dy, 0, 0, 0.).0);
                        }
                        other => panic!("{other:?}"),
                    }
                }
                let now = start + time;
                let mut momentum = None;
                if let Some(delta) = fling.step(now).filter(|delta| delta.y != 0.) {
                    wheel_frame = true;
                    let consumed = wheel(now, delta.y, 0, 4, 0.).0;
                    momentum = Some(consumed);
                    if !consumed {
                        fling.stop();
                    }
                }
                advance(now);
                if wheel_frame {
                    wheel_frame = send(now, 0., 0., &[bounces, rests, List(&[Int(10)])]).0;
                }
                let position = crate::with_page_snapshot(id, |s| {
                    let root = s.layout.root();
                    let at = |scroll| {
                        let (_, row, place) = s.layout.row_in_view(scroll).unwrap();
                        (row, place)
                    };
                    let (first, second) = if lists == 1 {
                        (at(root), None)
                    } else {
                        let [left, right] = s.layout.layout.tree.children(root) else { panic!() };
                        (at(*left), Some(at(*right)))
                    };
                    JumpFrame { first, second, touch, momentum }
                });
                positions.push(position.unwrap());
            }
            assert!(pending.is_empty());
            assert_eq!(positions.len(), frames + 1);
            assert!(crate::free(id));
            positions
        }

        let tape = parse(recording).unwrap();
        let tape = tape.as_record().unwrap();
        let page = tape.get("page").unwrap().as_record().unwrap();
        let frames = tape.get("frames").unwrap().as_int().unwrap() as usize;
        let mut events: Vec<_> =
            tape.get("events").unwrap().as_list().unwrap().iter().map(|event| event.as_record().unwrap()).collect();
        let is_jump = |event: &&Record| event.get("kind").unwrap().as_str() == Some("jump");
        let jump = events.iter().position(is_jump).unwrap();
        let landed = (at(events[jump]) * 60.).round() as usize + 1;
        let lists = match control {
            JumpControl::WithoutFlick => 1,
            JumpControl::WithoutJump => 2,
        };
        let moving = play(page, &events, frames, lists);
        let control = match control {
            JumpControl::WithoutFlick => &events[jump..],
            JumpControl::WithoutJump => {
                events.retain(|event| !is_jump(event));
                &events[..]
            }
        };
        (landed, moving, play(page, control, frames, lists))
    }

    #[test]
    fn a_jump_ends_the_movement_of_its_list_as_in_swift() {
        for recording in [
            include_str!("../../../../Tests/Fixtures/events/scroll-jump.json"),
            include_str!("../../../../Tests/Fixtures/events/scroll-jump-to-a-message.json"),
            include_str!("../../../../Tests/Fixtures/events/scroll-jump-from-a-bounce.json"),
        ] {
            let (landed, moving, resting) = replay_jump(recording, JumpControl::WithoutFlick);
            assert_ne!(moving[landed - 2].first, moving[landed - 1].first, "{recording}");
            for frame in landed..moving.len() {
                assert_eq!(moving[frame].first, resting[frame].first, "{recording}, frame {frame}");
            }
            assert_ne!(moving[landed].first, moving.last().unwrap().first, "{recording}");
        }
    }

    #[test]
    fn a_jump_in_another_list_leaves_a_glide_alone_as_in_swift() {
        let recording = include_str!("../../../../Tests/Fixtures/events/scroll-jump-in-another-list.json");
        let (landed, moving, without) = replay_jump(recording, JumpControl::WithoutJump);
        assert_eq!(moving[landed].second, Some((150, 0.)));
        assert_eq!(without[landed].second, Some((0, 0.)));
        assert_eq!(without[landed].momentum, Some(true));
        assert_ne!(without[landed - 1].first, without[landed].first);
        for frame in 0..moving.len() {
            let (a, b) = (&moving[frame], &without[frame]);
            assert_eq!((a.first, a.touch, a.momentum), (b.first, b.touch, b.momentum), "frame {frame}");
        }
    }

    #[test]
    fn hosted_wheel_rolls_in_pixels_at_the_current_page_density() {
        use Input::{Bool, Double, Int, List, Null};

        let document = test_document("ScrollView { Rect().frame(width: 200, height: 1000) }.frame(width: 200, height: 200)");
        let id = crate::page::host::tests::hosted_surface(&document, 0, 0);
        let send = |now, events: &[Input<'_>]| {
            let surface = [Int(200), Int(200), Double(now), Int(1), Double(1.5), Int(0), Null, Int(0)];
            hosted_input(id, &surface, 100., 50., events).unwrap();
            crate::with_page_snapshot(id, |s| s.layout.layout.offset(s.layout.root()).y).unwrap() * 1.5
        };
        let wheel = [Int(3), Int(100), Int(50), Int(0), Int(-3), Int(0), Int(0), Bool(false), Int(0), Bool(false)];
        send(0., &[List(&[Int(9), Bool(true), Bool(false)]), List(&wheel)]);
        for (step, pixels) in [(1., 15.), (2., 23.), (47., 180.)] {
            let offset = send(step / 144., &[List(&[Int(10)])]);
            assert!((offset - pixels).abs() < 1e-6, "{step} {offset}");
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_wheel_takes_the_lift_of_an_invisible_pull_only_while_the_host_bounces() {
        use Input::{Bool, Double, Int, List, Null};

        let document = test_document(r#"ScrollView { Rect().frame(width: 200, height: 1000) }.id("list").frame(width: 200, height: 200)"#);
        for (flags, rests) in [(0, false), (0, true), (2, false), (2, true)] {
            let id = crate::page::host::tests::hosted_surface(&document, 0, flags);
            let send = |now, x, y, events: &[Input<'_>]| {
                let surface = [Int(200), Int(200), Double(now), Int(1), Int(1), Int(flags), Null, Int(0)];
                let reply = hosted_input(id, &surface, x, y, events).unwrap();
                let consumed = reply.strip_prefix(b"LPU1").unwrap()[0];
                let offset = crate::with_page_snapshot(id, |s| s.layout.layout.offset(s.layout.root()).y).unwrap();
                (consumed, offset)
            };
            let rest_policy = [Int(24), Bool(rests)];
            let wheel = |now, bounces, dy, phase| {
                let rules = [Int(9), Bool(false), Bool(false)];
                let wheel = [Int(3), Double(100.), Double(50.), Double(0.), Double(dy), Int(phase), Int(0), Bool(true), Int(0), Bool(false)];
                send(now, 100., 50., &[List(&rules), List(&rest_policy), List(&[Int(23), Bool(bounces)]), List(&wheel)])
            };
            let frame = |now, bounces| send(now, 0., 0., &[List(&[Int(23), Bool(bounces)]), List(&rest_policy), List(&[Int(10)])]);

            assert_eq!(wheel(0.01, true, 9., 0).1, 0.);
            assert_eq!(frame(0.02, true), (1, 0.));
            assert_eq!(wheel(0.02, true, 0., 8), (1, 0.));
            assert_eq!(wheel(0.03, false, 9., 0), (0, 0.));
            assert_eq!(frame(0.04, false), (0, 0.));
            assert_eq!(wheel(0.04, false, 0., 8), (0, 0.));
            assert_eq!(wheel(0.05, true, 60., 0).1, -4.);
            assert_eq!(frame(0.06, false), (0, 0.));
            assert_eq!(wheel(0.06, true, 0., 8), (0, 0.));
            assert!(crate::free(id));
        }
    }

    fn wheel_scrolls(id: u64) -> Vec<[f64; 6]> {
        let answer = crate::page::motion(id);
        assert_eq!(answer.state, crate::DONE);
        let bytes = find::<Vec<u8>>(answer.id).unwrap();
        assert!(crate::free(answer.id));
        let mut data = &bytes[17..];
        let mut scrolls = Vec::new();
        while !data.is_empty() {
            let instance = count(&mut data);
            if [u32::MAX - 7, u32::MAX - 8].contains(&(instance as u32)) {
                assert!(!scrolls.is_empty());
                continue;
            }
            let _node = count(&mut data);
            if instance == u32::MAX as usize {
                assert!(!scrolls.is_empty());
                data = &data[12..];
                continue;
            }
            data = &data[8..];
            scrolls.push(std::array::from_fn(|_| f64::from_le_bytes(data.split_off(..8).unwrap().try_into().unwrap())));
        }
        scrolls
    }

    fn wheel_scroll_pulled(scrolls: Vec<[f64; 6]>, expected: usize) -> bool {
        assert_eq!(scrolls.len(), expected);
        let beyond = |offset: f64, content: f64, size: f64| offset < 0. || offset > (content - size).max(0.);
        scrolls.into_iter().any(|[x, y, width, height, frame_width, frame_height]| {
            beyond(x, width, frame_width) || beyond(y, height, frame_height)
        })
    }

    enum WheelTrace { Titles, Swipes, Glides }

    fn replay_wheels(code: &str, cases: std::str::Lines<'_>, trace: WheelTrace) -> [(usize, usize, usize); 2] {
        use Input::{Bool, Double, Int, List, Null, Text};
        use loom_runtime::layout::tree::Kind;

        let document: Vec<_> = (0..code.len()).step_by(2).map(|i| u8::from_str_radix(&code[i..i + 2], 16).unwrap()).collect();
        let mut counts = [(0, 0, 0); 2];
        let mut lifts = [(0, 0, 0); 2];
        for line in cases {
            let [rtl, steps, expected] = line.split('|').collect::<Vec<_>>()[..] else { panic!("{line}") };
            let rtl = rtl.parse::<bool>().unwrap();
            let count = &mut counts[usize::from(rtl)];
            count.0 += 1;
            assert_eq!(steps.split(';').count(), expected.split(';').count(), "{line}");
            let mut flags = if rtl { 2 } else { 0 };
            let id = crate::page::host::tests::hosted_surface(&document, 0, flags);
            let packet = |now, flags, context: &[Input<'_>], controls: &[Input<'_>]| {
                let surface = [Int(180), Int(300), Double(now), Int(1), Int(1), Int(flags), Null, Int(0)];
                [b"LPI1", &written(&[List(&surface), List(&[]), List(context), List(controls)])[..]].concat()
            };
            let advance = |now, flags, events: &[Input<'_>]| {
                let frame = crate::page::step(id, Some(&packet(now, flags, events, &[])), Output::Advance);
                assert_eq!(frame.state, crate::DONE, "{line}");
            };
            let mut now = 1.;
            let mut glide_owner = false;
            for (i, (action, expected)) in steps.split(';').zip(expected.split(';')).enumerate() {
                count.1 += 1;
                now += 0.016;
                advance(now, flags, &[]);
                let wheel = |y, dx: f64, dy, phase, momentum, precise| {
                    let (x, y) = (Int(90), Double(y));
                    let dx = Double(if rtl { -dx } else { dx });
                    let input = [Int(3), x, y, dx, Double(dy), Int(phase), Int(momentum), Bool(precise), Int(0), Bool(true)];
                    let data = packet(now, flags, &[x, y, Int(0)], &[List(&input)]);
                    let answer = dispatch(id, Some(&data));
                    assert_eq!(answer.state, crate::DONE, "{line}, step {i}");
                    let bytes = find::<Vec<u8>>(answer.id).unwrap();
                    assert!(crate::free(answer.id));
                    bytes
                };
                let mut consumed = None;
                let mut pulled = None;
                match action.split_whitespace().collect::<Vec<_>>().as_slice() {
                    ["turn", y, dx, dy] => {
                        wheel(y.parse().unwrap(), dx.parse().unwrap(), dy.parse().unwrap(), 0, 0, true);
                        glide_owner = true;
                    }
                    ["lift"] => {
                        let y = if matches!(trace, WheelTrace::Titles) { 15. } else { 0. };
                        wheel(y, 0., 0., 8, 0, true);
                        if matches!(trace, WheelTrace::Glides) {
                            pulled = Some(wheel_scroll_pulled(wheel_scrolls(id), 4));
                        }
                    }
                    ["cancel"] => {
                        wheel(0., 0., 0., 16, 0, true);
                        glide_owner = false;
                    }
                    ["glide", y, dx, dy] => {
                        let reply = wheel(y.parse().unwrap(), dx.parse().unwrap(), dy.parse().unwrap(), 0, 4, true);
                        consumed = Some(reply.strip_prefix(b"LPU1").unwrap()[0]);
                    }
                    ["notch", y, dy] => {
                        wheel(y.parse().unwrap(), 0., dy.parse().unwrap(), 0, 0, false);
                        glide_owner = true;
                    }
                    ["calm"] => flags |= 4,
                    [name @ ("top" | "grow" | "gone")] => advance(now, flags, &[List(&[Int(1), Text(name), List(&[])])]),
                    ["wait", seconds] => {
                        now += seconds.parse::<f64>().unwrap();
                        advance(now, flags, &[]);
                    }
                    _ => panic!("{action}"),
                }
                if matches!(trace, WheelTrace::Glides) {
                    advance(now, flags, &[]);
                }
                let expected = if matches!(trace, WheelTrace::Glides) && (action == "lift" || consumed.is_some()) {
                    let (offsets, marker) = expected.rsplit_once(' ').unwrap();
                    assert!(matches!(marker, "+" | "-"), "{line}");
                    if let Some(byte) = consumed {
                        assert_eq!(byte, u8::from(marker == "+"), "consumed: rtl {rtl}, {steps}, step {i} ({action})");
                        count.2 += 1;
                        if byte == 0 { glide_owner = false; }
                    } else {
                        let pulled = pulled.unwrap();
                        let still = glide_owner && flags & 4 != 0;
                        if still { glide_owner = false; }
                        assert_eq!(pulled || still, marker == "+", "lift: rtl {rtl}, {steps}, step {i}");
                        let totals = &mut lifts[usize::from(rtl)];
                        totals.0 += 1;
                        totals.1 += usize::from(pulled);
                        totals.2 += usize::from(still);
                    }
                    offsets
                } else {
                    expected
                };
                let actual = crate::with_page_snapshot(id, |s| {
                    let tree = &s.layout.layout.tree;
                    let node = |kind| tree.nodes.iter().position(|n| n.kind == kind).unwrap() as u32;
                    let offset = s.display.drawing().unwrap().segment_offset(s.layout, node(Kind::Segments));
                    match trace {
                        WheelTrace::Titles => format!("{:?} {offset:?}", tree.offset(node(Kind::Scroll)).y),
                        WheelTrace::Swipes => {
                            let log = s.session.values().text(s.session.state()[0]).unwrap();
                            format!("{offset:?} {log}")
                        }
                        WheelTrace::Glides => {
                            let mut offsets = Vec::new();
                            for e in (0..s.session.instances().len()).filter_map(|i| s.layout.element(i)) {
                                match tree.n(e).kind {
                                    Kind::Scroll => offsets.push(format!("{:?}", tree.offset(e).y)),
                                    Kind::HScroll => offsets.push(format!("{:?}", tree.offset(e).x)),
                                    _ => {}
                                }
                            }
                            offsets.push(format!("{offset:?}"));
                            offsets.join(" ")
                        }
                    }
                }).unwrap();
                assert_eq!(actual, expected, "rtl {rtl}, {steps}, step {i} ({action})");
            }
            assert!(crate::free(id));
        }
        if matches!(trace, WheelTrace::Glides) {
            assert_eq!(lifts, [(30, 2, 1); 2]);
        }
        counts
    }

    #[test]
    fn hosted_row_swipes_match_the_swift_recording() {
        use crate::page::{host, open_hosted, queries::query, step};
        use Input::{Bool, Double, Int, List, Null, Record, Text};

        const RECORDING: &str = include_str!("../../../runtime/tests/fixtures/row-swipes.txt");

        fn encoded(fields: &[Input<'_>]) -> Vec<u8> {
            let mut w = frame::Writer(b"LPI1".to_vec());
            library::input(&mut w, List(fields)).unwrap();
            w.0
        }

        extern "C" fn measure(_: u64, kind: u32, request: u64, _: usize) {
            if kind != host::TEXT { return; }
            let question = find::<Vec<u8>>(request).unwrap();
            for title in RECORDING.lines().nth(1).unwrap().split(';') {
                let mut fields = title.rsplitn(3, ' ');
                let height = fields.next().unwrap();
                let width = fields.next().unwrap();
                let text = match fields.next().unwrap() { "" => " ", text => text };
                let mut key = frame::Writer(Vec::new());
                library::input(&mut key, Text(text)).unwrap();
                if question.windows(key.0.len()).any(|part| part == key.0) {
                    let size = encoded(&[Double(width.parse().unwrap()), Double(height.parse().unwrap())]);
                    host::answer(request, Some(&size));
                    return;
                }
            }
        }

        fn swipes(id: u64) -> Option<Vec<(u64, f64)>> {
            let answer = query(id, &[Text("swipes")])?;
            let data = [b"LPI1\x06", &answer[..]].concat();
            packet(&data, |value| {
                let List([List(rows), _]) = value else { return None };
                rows.iter().map(|row| {
                    let List([Int(identity), Text(_), Bool(_), Bool(_), List(_), List(_)]) = row else { return None };
                    let place = query(id, &[Text("swipes"), Int(*identity)])?;
                    Some((*identity as u64, f64::from_le_bytes(place[..8].try_into().ok()?)))
                }).collect()
            })
        }

        let hex = RECORDING.lines().next().unwrap();
        let document: Vec<_> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        let mut counts = [(0, 0); 3];
        for case in RECORDING.split("\ncase ").skip(1) {
            let (name, steps) = case.split_once('\n').unwrap();
            let [_, rtl, calm] = name.split_whitespace().collect::<Vec<_>>()[..] else { panic!("{name}") };
            let flags = 2 * i64::from(rtl.parse::<bool>().unwrap()) + 4 * i64::from(calm.parse::<bool>().unwrap());
            let count = &mut counts[flags as usize / 2];
            count.0 += 1;
            let surface = |now| [Int(400), Int(420), Double(now), Int(1), Int(1), Int(flags), Null, Int(0)];
            let mut now = 1.;
            let opening = encoded(&[List(&surface(now)), List(&[]), List(&[]), Record(&[]), Null, Bool(false), Text("rawInputs")]);
            let opened = open_hosted(Some(&document), 2, Some(&opening), host::Asker::new(0, measure));
            assert_eq!(opened.state, crate::DONE, "{name}");
            let id = opened.id;
            for line in steps.lines() {
                let [action, log, places] = line.split(" | ").collect::<Vec<_>>()[..] else { panic!("{line}") };
                let words: Vec<_> = action.split_whitespace().collect();
                let number = |i: usize| words[i].parse::<f64>().unwrap();
                now += if words[0] == "wait" { number(1) } else { 0.016 };
                let events: &[Input<'_>] = match words[0] {
                    "work" => &[List(&[Int(1), Text("work"), List(&[Bool(words[1].parse().unwrap())])])],
                    "wheel" | "wait" => &[],
                    _ => panic!("{line}"),
                };
                let data = encoded(&[List(&surface(now)), List(&[]), List(events), List(&[])]);
                assert_eq!(step(id, Some(&data), Output::Advance).state, crate::DONE, "{name}: {line}");
                if words[0] == "wheel" {
                    let phase = match words[4] { "began" => 1, "changed" => 4, "ended" => 8, _ => panic!("{line}") };
                    let (x, y) = (Int(200), Double(number(1) * 70. + 35.));
                    let wheel = [Int(3), x, y, Double(number(2)), Double(number(3)), Int(phase), Int(0), Bool(true), Int(0), Bool(true)];
                    let data = encoded(&[List(&surface(now)), List(&[]), List(&[x, y, Int(0)]), List(&[List(&wheel)])]);
                    let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
                    let answer = dispatch(id, Some(&data));
                    assert_eq!(answer.state, crate::DONE, "{name}: {line}");
                    let bytes = find::<Vec<u8>>(answer.id).unwrap();
                    let reply = bytes.strip_prefix(b"LPU1").unwrap();
                    assert!(matches!(reply, [0 | 1, 0, 0, 0, 0] | [0 | 1, 0, 0, 0, 0, 1]), "{name}: {line}: {reply:?}");
                    let changed = crate::with_page_snapshot(id, |s| s.revision != revision).unwrap();
                    assert_eq!(reply.len() == 6, changed, "{name}: {line}");
                    assert!(crate::free(answer.id));
                }
                let mut rows = swipes(id).unwrap_or_else(|| panic!("{name}: {line}: invalid swipe reply"));
                let offsets: Vec<_> = crate::with_page_snapshot(id, |s| {
                    let actual = s.session.values().text(s.session.state()[0]).unwrap().replace(' ', ",");
                    assert_eq!(actual, log, "{name}: {line}");
                    s.session.instances().iter().filter_map(|row| {
                        let properties = row.properties.slice(s.session.properties()).unwrap();
                        if !properties.iter().any(|p| p.key == 137) { return None; }
                        let swipe = rows.iter().position(|&(identity, _)| identity == row.identity.0);
                        Some(swipe.map_or(0., |i| rows.swap_remove(i).1))
                    }).collect()
                }).unwrap();
                assert!(rows.is_empty(), "{name}: {line}: unmatched rows {rows:?}");
                let expected: Vec<_> = places.split_whitespace().map(|n| n.parse::<f64>().unwrap()).collect();
                assert_eq!(offsets, expected, "{name}: {line}");
                count.1 += 1;
            }
            assert!(crate::free(id));
        }
        assert_eq!(counts, [(16, 231); 3]);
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
                        assert!(matches!(reply[0], 0 | 1 | 5) && reply[5..].len() / 5 >= changes as usize, "{name}: {step}");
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

    #[test]
    fn closing_a_swiped_row_does_not_clear_the_search_behind_it() {
        use Input::{Bool, Int, List, Null};
        let id = hosted(r#"
            state query = "cat"
            ZStack(alignment: .topLeading) {
                SearchField("Search", text: $query).frame(width: 200, height: 30)
                Rect().frame(width: 180, height: 50).reveal(leading: [["id": "read", "title": "Read"]]) { }
            }.fillWidth().fillHeight()
        "#);
        let surface = [Int(200), Int(100), Int(1), Int(1), Int(1), Int(12), Null, Int(1)];
        for (dx, phase) in [(80, 1), (0, 8)] {
            let wheel = [Int(3), Int(150), Int(15), Int(dx), Int(0), Int(phase), Int(0), Bool(true), Int(0), Bool(true)];
            hosted_input(id, &surface, 150., 15., &[List(&wheel)]).unwrap();
        }
        let (x, y) = (Int(183), Int(15));
        for (taken, expected) in [(5, "cat"), (0, "")] {
            let down = hosted_input(id, &surface, 183., 15., &[List(&[Int(0), x, y, Int(1)])]).unwrap();
            assert_eq!(down[4], taken);
            hosted_input(id, &surface, 183., 15., &[List(&[Int(1), x, y, Null, Bool(false)])]).unwrap();
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), expected);
            }).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_view_swipe_in_the_same_packet_does_not_cancel_search_clear() {
        use Input::{Bool, Int, List, Null};
        let id = open(r#"
            state query = "cat"
            VStack(spacing: 0) {
                SearchField("Search", text: $query).frame(width: 200, height: 30)
                Rect().frame(width: 200, height: 70).onSwipe { emit("page", direction) }
            }
        "#);
        let surface = [Int(200), Int(100), Int(1), Int(1), Int(1), Int(12), Null, Int(1)];
        let wheel = [Int(3), Int(150), Int(60), Int(80), Int(0), Int(1), Int(0), Bool(true), Int(0), Bool(true)];
        let press = [Int(0), Int(183), Int(15), Int(1)];
        let down = hosted_input(id, &surface, 183., 15., &[List(&wheel), List(&press)]).unwrap();
        assert_eq!(down[4], 1);
        let release = [Int(1), Int(183), Int(15), Null, Bool(false)];
        hosted_input(id, &surface, 183., 15., &[List(&release)]).unwrap();
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn search_clear_respects_the_control_under_the_pointer() {
        use Input::{Bool, Int, List, Null};
        for (cover, expected) in [
            ("", ""),
            (r##"Rect().fill("#808080").frame(width: 200, height: 30).onTap { emit("tap") }.aboveNatives()"##, "cat"),
            (r##"Rect().fill("#808080").frame(width: 200, height: 30).onTap { emit("tap") }.aboveNatives().hitThrough(true)"##, ""),
            (r##"Rect().fill("#808080").frame(width: 200, height: 30).onTap { emit("tap") }"##, ""),
        ] {
            let id = open(&format!(r#"
                state query = "cat"
                ZStack {{
                    SearchField("Search", text: $query).frame(width: 200, height: 30)
                    {cover}
                }}"#));
            let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
            let (x, y) = (Int(183), Int(50));
            for event in [&[Int(0), x, y, Int(1)][..], &[Int(1), x, y, Null, Bool(false)]] {
                hosted_input(id, &surface, 183., 50., &[List(event)]).unwrap();
            }
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), expected, "{cover}");
            }).unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn search_clear_click_empties_focused_query_then_ends_search() {
        let id = open(r#"state query = "cat" SearchField("Search", text: $query).frame(width: 300, height: 30)"#);
        type_field(id, Typed::Focus(Some(0), None));
        let point = Point { x: 183., y: 50. };
        for click in 0..2 {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let surface = live.surface;
            follow_press(live, &Control::ClickPress { point, clicks: 1 }, surface, 0);
            follow_press(live, &Control::Release { point, window_local: None, cancelled: false }, surface, 0);
            drop(guard);
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "");
                assert_eq!(s.layout.focused_field().is_some(), click == 0, "click {click}");
            }).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn the_cross_of_a_search_without_the_keyboard_empties_it_and_takes_none() {
        let id = open(r#"state query = "cat" SearchField("Search", text: $query).frame(width: 300, height: 30)"#);
        let point = Point { x: 183., y: 50. };
        for click in 0..2 {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let surface = live.surface;
            follow_press(live, &Control::ClickPress { point, clicks: 1 }, surface, 0);
            follow_press(live, &Control::Release { point, window_local: None, cancelled: false }, surface, 0);
            drop(guard);
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "");
                assert!(s.layout.focused_field().is_none(), "click {click}");
            }).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn the_cross_of_a_search_that_was_left_empties_it_and_then_closes_it() {
        use Input::{Bool, Int, List, Null, Text};

        for loading in ["", ".loading(true)"] {
            install_field_host();
            let id = test_page(&format!(r#"
                state query = "cat"
                state log = ""
                VStack(spacing: 0) {{
                    SearchField("Search", text: $query).id("find").frame(width: 200, height: 30){loading}
                        .onFocus {{ log = "\(log)\(focused) \(responder), " }}
                        .onChange {{ log = "\(log)\(newValue)!, " }}
                    Spacer()
                }}.frame(width: 200, height: 100)
            "#));
            let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
            let send = |x: i64, event: &[Input<'_>]| { hosted_input(id, &surface, x as f64, 15., &[List(event)]).unwrap(); };
            let click = |x: i64| {
                send(x, &[Int(0), Int(x), Int(15), Int(1)]);
                send(x, &[Int(1), Int(x), Int(15), Null, Bool(false)]);
            };
            let mut seen = 0;
            let mut heard = || crate::with_page_snapshot(id, |s| {
                let text = |at: usize| s.session.values().text(s.session.state()[at]).unwrap().to_owned();
                let log = text(1);
                (text(0), log[std::mem::replace(&mut seen, log.len())..].to_owned(), s.layout.focused_field().is_some())
            }).unwrap();
            send(0, &[Int(16), Text("find"), Int(0)]);
            send(0, &[Int(16), Int(-1)]);
            assert_eq!(heard(), ("cat".into(), "true true, true false, ".into(), false), "{loading}");
            click(183);
            assert_eq!(heard(), (String::new(), "!, ".into(), false), "{loading}");
            click(183);
            assert_eq!(heard(), (String::new(), "false false, ".into(), false), "{loading}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn the_cross_of_one_left_search_does_not_close_another() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let id = test_page(r#"
            state first = "cat"
            state second = "dog"
            state log = ""
            VStack(spacing: 0) {
                SearchField("First", text: $first).id("a").frame(width: 200, height: 30)
                    .onFocus { log = "\(log)a \(focused), " }
                SearchField("Second", text: $second).id("b").frame(width: 200, height: 30)
                    .onFocus { log = "\(log)b \(focused), " }
                Spacer()
            }.frame(width: 200, height: 100)
        "#);
        let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let send = |y: i64, event: &[Input<'_>]| { hosted_input(id, &surface, 183., y as f64, &[List(event)]).unwrap(); };
        let click = |y: i64| {
            send(y, &[Int(0), Int(183), Int(y), Int(1)]);
            send(y, &[Int(1), Int(183), Int(y), Null, Bool(false)]);
        };
        let mut seen = 0;
        let mut heard = || crate::with_page_snapshot(id, |s| {
            let text = |at: usize| s.session.values().text(s.session.state()[at]).unwrap().to_owned();
            let log = text(2);
            (text(0), text(1), log[std::mem::replace(&mut seen, log.len())..].to_owned())
        }).unwrap();
        send(0, &[Int(16), Text("a"), Int(0)]);
        send(0, &[Int(16), Text("b"), Int(0)]);
        send(0, &[Int(16), Int(-1)]);
        assert_eq!(heard(), ("cat".into(), "dog".into(), "a true, a true, b true, b true, ".into()));
        click(15);
        assert_eq!(heard(), (String::new(), "dog".into(), String::new()));
        click(45);
        assert_eq!(heard(), (String::new(), String::new(), String::new()));
        click(15);
        assert_eq!(heard(), (String::new(), String::new(), "a false, ".into()));
        click(45);
        assert_eq!(heard(), (String::new(), String::new(), "b false, ".into()));
        assert!(crate::free(id));
    }

    #[test]
    fn a_search_field_inside_margins_clears_under_its_button() {
        let id = open(r#"state query = "cat" ZStack(alignment: .topLeading) { HStack(spacing: 0) { ZStack { SearchField("Search", text: $query).frame(width: 100, height: 30) }.frame(width: 100, height: 30).margin(leading: 60) }.margin(top: 40) }.frame(width: 200, height: 100)"#);
        let point = Point { x: 143., y: 55. };
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let surface = live.surface;
        follow_press(live, &Control::ClickPress { point, clicks: 1 }, surface, 0);
        follow_press(live, &Control::Release { point, window_local: None, cancelled: false }, surface, 0);
        drop(guard);
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn cancelled_search_clear_press_does_not_consume_next_release() {
        let id = open(r#"state query = "cat" SearchField("Search", text: $query).frame(width: 300, height: 30)"#);
        let point = Point { x: 183., y: 50. };
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let surface = live.surface;
        follow_press(live, &Control::ClickPress { point, clicks: 1 }, surface, 0);
        follow_press(live, &Control::CancelPress, surface, 0);
        follow_press(live, &Control::Release { point, window_local: None, cancelled: false }, surface, 0);
        drop(guard);
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "cat");
        }).unwrap();
        assert!(crate::free(id));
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
        surface.renders_frames = true;
        perform(live, surface, &[], &[], Output::Advance).unwrap();
        id
    }

    pub(crate) fn type_field(id: u64, input: Typed<'_>) -> u8 {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        type_into(live, input, live.surface).unwrap()[4]
    }

    #[test]
    fn the_buttons_inside_a_field_show_an_arrow_and_its_text_a_text_cursor_as_in_swift() {
        use Input::Bool;

        install_field_host();
        let id = hosted(r#"
            state find = "cats"
            state empty = ""
            state people = "ann"
            VStack(spacing: 10, alignment: .leading) {
                SearchField("Find", text: $find).id("full").frame(width: 200, height: 30)
                SearchField("Find", text: $empty).id("empty").frame(width: 200, height: 30)
                TokenField("People", text: $people, tokens: [["id": 1, "title": "Ann"], ["id": 2, "title": "Bob"]]).id("people").frame(width: 200, height: 60)
                TextField("Name").id("name").frame(width: 200, height: 30)
            }.padding(20).frame(width: 320, height: 240, alignment: .topLeading)
        "#);
        send_to_field(id, &[Input::Int(5), Bool(true)]);
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let page = &mut guard.as_mut().unwrap().page;
        let shown = page.snapshot().unwrap();
        let places = ["full", "empty", "people", "name"].map(|name| {
            let at = shown.layout.unique_instance(shown.session, name, None).unwrap()[0].unwrap();
            let frame = shown.layout.shifted_frame(shown.layout.element(at as usize).unwrap());
            let chip = shown.layout.token_rect(shown.session.instances()[at as usize].identity, 2);
            (name, frame, chip)
        });
        let mut look = |x: f64, y: f64| page.cursor_at(Point { x, y }, false).unwrap().map(str::to_owned);
        for (name, frame, chip) in places {
            let (middle, right) = (frame.y + frame.height / 2., frame.x + frame.width);
            let button = match chip {
                Some(chip) => look(frame.x + chip.x + 4., frame.y + chip.y + chip.height / 2.),
                None => look(right - 18., middle),
            };
            let expected = if matches!(name, "full" | "people") { "arrow" } else { "iBeam" };
            assert_eq!(button.as_deref(), Some(expected), "{name}");
            assert_eq!(look(right - 60., frame.y + frame.height - 3.).as_deref(), Some("iBeam"), "{name}");
        }
        drop(guard);
        assert!(crate::free(id));
    }

    #[test]
    fn a_typed_field_reports_each_change_of_responder_once() {
        let id = open(r#"
            state log = ""
            state note = ""
            VStack {
                TextField("A", text: $note).onFocus { if focused && responder && animated { log += "A"; emit("focus", focused) } else { log += "a" } }
                TextField("B", text: $note).onFocus { if focused { log += "B" } else { log += "b" } }
            }
        "#);
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let mut surface = live.surface;
            surface.renders_frames = true;
            perform(live, surface, &[], &[], Output::Advance).unwrap();
        }
        let steps = [(Some(0), "A"), (Some(0), "A"), (Some(1), "AaB"), (None, "AaBb")];
        for (index, (field, expected)) in steps.into_iter().enumerate() {
            type_field(id, Typed::Focus(field, None));
            if index == 0 {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                let at = Typed::hit(Caret { index: 0, upstream: false }, 1, false);
                let rules = Segmented { clusters: character_ends, words: |_| vec![] };
                live.page.continue_edit(at, &rules, &Rows::default(), System::Linux, live.surface, &mut live.metrics, true).unwrap();
                assert_eq!(live.page.snapshot().unwrap().session.effects().len(), 1);
            }
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), expected);
            }).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn tab_from_a_key_entry_selects_the_first_text_field() {
        use Input::{Bool, Int, List};
        let id = open(
            r#"
            state name = "Ada"
            VStack { KeyEntry(text: "123", selection: [0, 0]).frame(height: 30).onChange {} TextField("Name", text: $name) }
        "#,
        );
        type_field(id, Typed::Focus(Some(0), None));
        {
            let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Int);
            let mut packet = b"LPI1".to_vec();
            packet.extend(written(&[
                List(&surface),
                List(&[]),
                List(&[Int(0); 3]),
                List(&[List(&[Int(5), Bool(true)]), List(&[Int(19)])]),
            ]));
            let answer = dispatch(id, Some(&packet));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.layout.focused_field().unwrap().1.edit.selection(), 0..3);
            })
            .unwrap();
            type_field(id, Typed::Unmark);
        }
        type_field(id, Typed::Text("B"));
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "B");
        })
        .unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_focus_handler_can_add_and_remove_views() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let search = r#"SearchField("Find", text: $find).id("find").frame(width: 200, height: 40)
            .onFocus { searching = focused; log = "\(log)\(focused) \(responder), " }"#;
        let view = "Rect().frame(width: 200, height: 20)";
        let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        for (body, [closed, open]) in [
            (format!("if !searching {{ {view} }}\n{search}"), [20., 0.]),
            (format!("if searching {{ {view} }}\n{search}"), [0., 20.]),
            (format!("{search}\nif !searching {{ {view} }}"), [0., 0.]),
            (format!("{search}\nif searching {{ {view} }}"), [0., 0.]),
        ] {
            for focus in [&[Int(5), Bool(true)][..], &[Int(16), Text("find"), Int(0)]] {
                let id = test_page(&format!(r#"
                    state log = ""
                    state find = ""
                    state searching = false
                    VStack(spacing: 0) {{
                        {body}
                        Spacer()
                    }}.frame(width: 320, height: 240)
                "#));
                let check = |event: &[Input<'_>], place: f64, log: &str, find: &str| {
                    let answer = hosted_input(id, &surface, 0., 0., &[List(event)]).unwrap_or_else(|| panic!("{body} {event:?}"));
                    crate::with_page_snapshot(id, |s| {
                        let text = |at: usize| s.session.values().text(s.session.state()[at]).unwrap();
                        let at = s.layout.unique_instance(s.session, "find", None).unwrap()[0].unwrap();
                        let top = s.layout.shifted_frame(s.layout.element(at as usize).unwrap()).y;
                        assert_eq!((top, &*text(0), &*text(1)), (place, log, find), "{body} {event:?}");
                    }).unwrap();
                    answer[4] & 1
                };
                check(&[Int(10)], closed, "", "");
                let taken = check(focus, open, "true true, ", "");
                assert!(matches!(focus[0], Int(5)) || taken == 1, "{body}");
                assert_eq!(check(&[Int(12), Text("X")], open, "true true, ", "X"), 1, "{body}");
                assert!(crate::free(id));
            }
        }
    }

    #[test]
    fn a_field_that_goes_away_with_the_keyboard_reports_the_end_of_its_focus_once() {
        use Input::{Int, Text};

        install_field_host();
        for field in [
            r#"TextField("Find", text: $find)"#,
            r#"SearchField("Find", text: $find)"#,
            r#"TokenField("Find", text: $find, tokens: [])"#,
            r#"TokenField("Find", text: $find, tokens: [["id": 1, "title": "Ann"]])"#,
        ] {
            let id = hosted(&format!(r#"
                state log = ""
                state find = ""
                state shown = true
                VStack(spacing: 0) {{
                    if shown {{
                        {field}.id("find").frame(width: 180, height: 40)
                            .onChange {{ if newValue == "ab" {{ shown = false }} }}
                            .onFocus {{ log = "\(log)\(focused) \(responder) \(animated), " }}
                    }}
                    TextField("Name").id("name").frame(width: 180, height: 30)
                }}
            "#));
            assert_eq!(send_to_field(id, &[Int(16), Text("find"), Int(0)]), 1, "{field}");
            send_to_field(id, &[Int(12), Text("a")]);
            assert_eq!(field_state(id).0, "true true true, ", "{field}");
            send_to_field(id, &[Int(12), Text("b")]);
            let left = "true true true, false false true, ";
            assert_eq!(field_state(id), (left.to_owned(), "ab".to_owned(), None), "{field}");
            send_to_field(id, &[Int(16), Text("name"), Int(0)]);
            assert_eq!(field_state(id).0, left, "{field}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_click_in_an_open_search_moves_the_caret_and_its_cross_is_left_to_the_release() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let id = test_page(r#"
            state query = "cats"
            state log = ""
            VStack(spacing: 0) {
                SearchField("Search", text: $query).id("find").frame(width: 200, height: 30)
                    .onFocus { log = "\(log)\(focused) \(responder), " }
                Spacer()
            }.frame(width: 200, height: 100)
        "#);
        let send = |x: i64, event: &[Input<'_>]| hosted_input(id, &surface, x as f64, 15., &[List(event)]).unwrap()[4];
        let click = |x: i64| {
            send(x, &[Int(0), Int(x), Int(15), Int(1)]);
            let flags = send(x, &[Int(16), Null, Int(x), Int(15), Int(1), Bool(false)]);
            send(x, &[Int(1), Int(x), Int(15), Null, Bool(false)]);
            flags
        };
        let check = |query: &str, log: &str| crate::with_page_snapshot(id, |s| {
            let text = |at: usize| s.session.values().text(s.session.state()[at]).unwrap();
            assert_eq!((&*text(0), &*text(1)), (query, log));
        }).unwrap();
        assert_eq!(click(100), 8);
        check("cats", "");
        assert_eq!(send(0, &[Int(16), Text("find"), Int(0)]) & 1, 1);
        assert_eq!(click(160), 1);
        assert_eq!(send(0, &[Int(12), Text("!")]) & 1, 1);
        check("cats!", "true true, ");
        assert_eq!(click(183), 0);
        check("", "true true, ");
        assert_eq!(send(0, &[Int(12), Text("a")]) & 1, 1);
        check("a", "true true, ");
        assert!(crate::free(id));
    }

    #[test]
    fn a_focus_handler_can_shut_its_own_field() {
        use Input::{Bool, Int, List, Null};

        install_field_host();
        let id = test_page(r#"
            state log = ""
            state shut = false
            state name = ""
            TextField("Name", text: $name).disabled(shut).frame(width: 200, height: 40)
                .onFocus { shut = focused; log = "\(log)\(focused) \(responder), " }
        "#);
        let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        for told in ["true true, false false, ", "true true, false false, true true, false false, "] {
            for event in [&[Int(5), Bool(true)][..], &[Int(10)]] {
                hosted_input(id, &surface, 0., 0., &[List(event)]).unwrap();
                let log = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap();
                assert_eq!(log, told);
            }
            assert!(find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.focused_identity().is_none());
        }
        assert!(crate::free(id));
    }

    #[test]
    fn tab_selects_the_whole_text_of_every_kind_of_field() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        for inactive in [0, 64] {
            let id = test_page(r#"
                state line = "Hello big world"
                state secret = "hunter"
                state link = "durov"
                state robot = "echo"
                state find = "cats"
                state people = "ann"
                VStack(spacing: 0) {
                    TextField("Line", text: $line).frame(width: 200, height: 30)
                    TextField("Secret", text: $secret).secure().frame(width: 200, height: 30)
                    TextField("Link", text: $link).prefix("t.me/").frame(width: 200, height: 30)
                    TextField("Robot", text: $robot).suffix("bot").frame(width: 200, height: 30)
                    SearchField("Find", text: $find).frame(width: 200, height: 30)
                    TokenField("People", text: $people, tokens: []).frame(width: 200, height: 30)
                }
            "#);
            let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8 | inactive), Null, Int(1)];
            let tab = |forward: bool, at: usize, length: usize, letter: &str| {
                let mut selected = Vec::new();
                for events in [&[List(&[Int(5), Bool(forward)]), List(&[Int(19)])][..], &[List(&[Int(15)])], &[List(&[Int(12), Text(letter)])]] {
                    hosted_input(id, &surface, 0., 0., events).unwrap();
                    selected.push(crate::with_page_snapshot(id, |s| s.layout.focused_field().unwrap().1.edit.selection()).unwrap());
                }
                assert_eq!(selected, [0..length, 0..length, 1..1], "field {at}, flags {inactive}");
                crate::with_page_snapshot(id, |s| {
                    assert_eq!(s.session.values().text(s.session.state()[at]).unwrap(), letter, "field {at}, flags {inactive}");
                }).unwrap();
            };
            for (at, length) in [15, 6, 5, 4, 4, 3].into_iter().enumerate() {
                tab(true, at, length, "X");
            }
            for at in (0..5).rev() {
                tab(false, at, 1, "Y");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn tab_selects_the_next_text_after_the_app_rewrote_the_typed_one() {
        use Input::{Bool, Int, List, Text};

        install_field_host();
        let id = test_page(r#"
            state phone = ""
            state name = "Ada"
            VStack(spacing: 0) {
                TextField("Phone", text: $phone).frame(width: 200, height: 30).onChange { phone = "+\(newValue)" }
                TextField("Name", text: $name).frame(width: 200, height: 30)
            }
        "#);
        for event in [&[Int(5), Bool(true)][..], &[Int(15)], &[Int(12), Text("1")], &[Int(5), Bool(true)]] {
            field_list_input(id, 0., 0., &[List(event)]).unwrap();
        }
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "+1");
            assert_eq!(s.layout.focused_field().unwrap().1.edit.selection(), 0..3);
        }).unwrap();
        assert!(crate::free(id));
    }

    fn token_field(people: usize, query: &str, more: &str) -> u64 {
        token_page(people, query, more, r#"TextField("Name").id("name").frame(width: 180, height: 30)"#)
    }

    fn token_page(people: usize, query: &str, more: &str, below: &str) -> u64 {
        install_field_host();
        let people: Vec<_> = (1..=people).map(|id| format!(r#"["id": {id}, "title": "P{id}"]"#)).collect();
        hosted(&format!(r#"
            state log = ""
            state query = "{query}"
            state people = [{}]
            VStack(spacing: 0) {{
                TokenField("Find", text: $query, tokens: people).id("find").frame(width: 180, height: 60)
                    .onRemove {{ log += "remove " + (id == nil ? "nil" : str(id)) + ", "; people = filter(people, p => p.id != id) }}
                    .onChange {{ log += "change " + newValue + ", " }}{more}
                {below}
            }}
        "#, people.join(", ")))
    }

    fn send_to_field(id: u64, event: &[Input<'_>]) -> u8 {
        field_list_input(id, 0., 0., &[Input::List(event)]).unwrap()[4]
    }

    fn press_in_field(id: u64, name: &str, flags: u32) -> u8 {
        send_to_field(id, &[Input::Int(11), Input::Text(name), Input::Null, Input::Int(flags.into())])
    }

    fn field_state(id: u64) -> (String, String, Option<(std::ops::Range<usize>, Option<i64>)>) {
        crate::with_page_snapshot(id, |s| {
            let text = |at: usize| s.session.values().text(s.session.state()[at]).unwrap().to_owned();
            let field = s.layout.focused_field().map(|(at, field)| (field.edit.selection(), s.layout.chosen_token(at).map(|token| token.id)));
            (text(0), text(1), field)
        }).unwrap()
    }

    fn token_point(id: u64) -> (Input<'static>, Input<'static>) {
        let chips = told(id, false).unwrap();
        let frame = &chips[0][7..11];
        let number = |i: usize| frame[i].parse::<f64>().unwrap();
        let x = number(0) + 4.;
        (Input::Double(x), Input::Double(number(1) + number(3) / 2.))
    }

    fn token_editor(id: u64) -> Vec<u8> {
        super::super::queries::query(id, &[Input::Text("editing")]).unwrap()
    }

    fn press_token_field(id: u64, x: Input<'_>, y: Input<'_>) -> bool {
        use Input::{Bool, Int, Null};
        send_to_field(id, &[Int(0), x, y, Int(1)]);
        let flags = send_to_field(id, &[Int(16), Null, x, y, Int(1), Bool(false)]);
        flags & 1 != 0 && !token_editor(id).is_empty()
    }

    fn release_token_field(id: u64, x: Input<'_>, y: Input<'_>) {
        use Input::{Bool, Int, Null};
        send_to_field(id, &[Int(1), x, y, Null, Bool(false), Int(1)]);
    }

    fn click_token_field(id: u64, x: Input<'_>, y: Input<'_>) -> bool {
        let opened = press_token_field(id, x, y);
        release_token_field(id, x, y);
        opened
    }

    #[test]
    fn token_clear_press_released_on_the_name_opens_the_editor() {
        use Input::{Bool, Double, Int, List, Text};
        let id = token_field(1, "", "");
        send_to_field(id, &[Int(16), Text("name"), Int(0)]);
        let (x, y) = token_point(id);
        let chips = told(id, false).unwrap();
        let edge = |i: usize| chips[0][i].parse::<f64>().unwrap();
        assert!(!press_token_field(id, Double(edge(7) + edge(9) - 14.5), y));
        release_token_field(id, x, y);
        assert_eq!(field_state(id).2, Some((0..0, Some(1))));
        let editor = token_editor(id);
        if !editor.is_empty() {
            let [lease, field] = [0, 12].map(|at| i64::from_le_bytes(editor[at..at + 8].try_into().unwrap()));
            let context = [Int(0), Int(0), Int(0), Bool(true), List(&[Int(id as i64), Int(field), Int(lease)])];
            let packet = written(&[List(&small_surface(0.)), List(&[]), List(&context), List(&[List(&[Int(12), Text("b")])])]);
            let sent = dispatch(id, Some(&[b"LPI1", &packet[..]].concat()));
            assert_eq!(sent.state, crate::DONE);
            assert!(crate::free(sent.id));
        }
        assert_eq!(field_state(id).1, "b");
        assert!(crate::free(id));
    }

    fn release_token_after_composition(id: u64) -> Vec<u8> {
        use Input::{Bool, Int, List, Null, Text};
        let send = |event: &[Input<'_>]| reported(id, 0., &[List(event)]);
        send(&[Int(16), Text("other"), Int(0)]);
        send(&[Int(14), Text("7"), Int(1), Int(1)]);
        assert_eq!(edited(id).unwrap().0, "7");
        let (x, y) = token_point(id);
        send(&[Int(0), x, y, Int(1)]);
        send(&[Int(16), Null, x, y, Int(1), Bool(false)]);
        send(&[Int(1), x, y, Null, Bool(false), Int(1)])
    }

    #[test]
    fn a_press_that_leaves_a_composing_field_names_its_text_to_the_host_once() {
        use Input::{Bool, Double, Int, List, Null, Text};
        install_field_host();
        let id = hosted(r#"VStack(spacing: 0) { TextField("Note").limit(3).id("note").frame(height: 30); Text("Next").frame(width: 200, height: 60) }"#);
        let send = |event: &[Input<'_>]| reported(id, 0., &[List(event)]);
        send(&[Int(16), Text("note"), Int(0)]);
        send(&[Int(14), Text("abcdef"), Int(6), Int(6)]);
        let (x, y) = (Double(60.), Double(60.));
        let replies = [
            send(&[Int(0), x, y, Int(1)]),
            send(&[Int(16), Null, x, y, Int(1), Bool(false)]),
            send(&[Int(1), x, y, Null, Bool(false), Int(1)]),
        ];
        assert_eq!(replies.iter().map(|reply| says(reply, "abc")).collect::<Vec<_>>().iter().sum::<usize>(), 1, "{replies:?}");
        assert_eq!(replies.iter().map(|reply| says(reply, "note")).sum::<usize>(), 1, "{replies:?}");
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_returns_the_named_commit_to_the_host() {
        let id = token_page(1, "", "", r#"TextField("Digits").id("other").allow("[0-9]")"#);
        let reply = release_token_after_composition(id);
        assert_eq!(field_state(id).2, Some((0..0, Some(1))));
        assert_eq!(says(&reply, "LPF1"), 0);
        let mut rest = &reply[5..];
        let looks = count(&mut rest);
        rest = &rest[5 * looks..];
        assert_eq!(rest.first(), Some(&2));
        assert_eq!(rest[1] & 128, 128);
        rest = &rest[2..];
        assert_eq!((text(&mut rest), text(&mut rest)), ("other".into(), "7".into()));
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_refused_after_commit_does_not_select_on_later_focus() {
        use Input::{Int, List, Text};
        let id = token_page(1, "", r#".disabled(log == "7")"#, r#"TextField("Digits", text: $log).id("other").allow("[0-9]")"#);
        release_token_after_composition(id);
        assert_eq!(slot(id, 0), "7");
        assert_eq!(edited(id).unwrap().0, "7");
        requested(id, &[Text("send"), Int(1), List(&[Int(0), Int(0), Text("")])]);
        reported(id, 1., &[List(&[Int(16), Text("find"), Int(0)])]);
        assert_eq!(field_state(id).2, Some((0..0, None)));
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_respects_tab_to_minutes() {
        use Input::{Bool, Int, Text};
        let id = token_page(1, "", "", r#"TimePicker(time: ["hours": 9, "minutes": 5]).id("time").frame(width: 180, height: 30)"#);
        let part = || crate::with_page_snapshot(id, |s| {
            (0..s.session.instances().len()).find_map(|at| s.layout.time_field(at as u32))
        }).unwrap();
        send_to_field(id, &[Int(16), Text("time"), Int(0)]);
        assert_eq!(part(), Some(0));
        let (x, y) = token_point(id);
        assert!(press_token_field(id, x, y));
        send_to_field(id, &[Int(5), Bool(true)]);
        assert_eq!(part(), Some(1));
        release_token_field(id, x, y);
        assert_eq!(part(), Some(1));
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_commits_the_previous_filtered_composition() {
        use Input::{Int, Text};
        let id = token_page(1, "", "", r#"TextField("Digits", text: $log).id("other").allow("[0-9]")"#);
        send_to_field(id, &[Int(16), Text("other"), Int(0)]);
        send_to_field(id, &[Int(14), Text("7"), Int(1), Int(1)]);
        let composing = token_editor(id);
        assert_eq!(edited(id).unwrap().0, "7");
        let (x, y) = token_point(id);
        assert!(press_token_field(id, x, y));
        release_token_field(id, Int(0), Int(0));
        assert_eq!(token_editor(id), composing);
        assert_eq!(field_state(id).0, "");
        assert!(click_token_field(id, x, y));
        assert_eq!(field_state(id).0, "7");
        assert_eq!(field_state(id).2, Some((0..0, Some(1))));
        assert!(crate::free(id));
    }

    #[test]
    fn token_press_waits_for_release_to_leave_a_special_editor() {
        use Input::{Int, Text};
        let fields = ["CodeField(count: 3)", r#"KeyEntry(text: "12", selection: [0, 0])"#,
            r#"TimePicker(time: ["hours": 9, "minutes": 5])"#];
        let kept = fields.map(|field| {
            let id = token_page(1, "", "", &format!(r#"{field}.id("other").frame(width: 180, height: 30)"#));
            send_to_field(id, &[Int(16), Text("other"), Int(0)]);
            let other = token_editor(id);
            assert!(!other.is_empty(), "{field}");
            let (x, y) = token_point(id);
            assert!(press_token_field(id, x, y));
            release_token_field(id, Int(0), Int(0));
            let kept = token_editor(id) == other;
            assert!(click_token_field(id, x, y));
            assert_eq!(field_state(id).2, Some((0..0, Some(1))));
            assert!(!token_editor(id).is_empty(), "{field}");
            send_to_field(id, &[Int(12), Text("b")]);
            assert_eq!(field_state(id).1, "b");
            assert!(crate::free(id));
            kept
        });
        assert_eq!(kept, [true; 3]);
    }

    #[test]
    fn a_press_names_the_same_field_as_the_editor_for_every_kind_of_field() {
        use Input::{Double, Int, Text};
        for field in ["TextField(\"Name\")", "SearchField(\"Search\")", "TokenField(\"Find\", tokens: [])", "CodeField(count: 3)",
            "KeyEntry(text: \"12\", selection: [0, 0])", "TimePicker(time: [\"hours\": 9, \"minutes\": 5])"] {
            install_field_host();
            let id = hosted(&format!(r#"
                VStack(spacing: 0) {{
                    ZStack {{
                        {field}.id("used").frame(width: 180, height: 30)
                        TextField("Off").disabled(true).frame(width: 180, height: 30)
                    }}
                    TextField("Other").frame(width: 180, height: 30)
                    Rect().fillHeight()
                }}
            "#));
            let handle = find::<PageHandle>(id).unwrap();
            handle.lock().unwrap().as_mut().unwrap().metrics.hosted.as_mut().unwrap().raw_inputs = true;
            send_to_field(id, &[Int(16), Text("used"), Int(0)]);
            let [used, other, outside] = [15., 45., 75.]
                .map(|y| super::super::queries::query(id, &[Text("fieldTakesPress"), Double(100.), Double(y)]).unwrap());
            assert_eq!(used, token_editor(id)[12..20], "{field}");
            assert!(other.len() == 8 && other != used, "{field}");
            assert!(outside.is_empty(), "{field}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn token_release_reports_entry_focus_once() {
        use Input::{Bool, Int, List, Null, Text};
        let id = token_page(1, "", "", r#"
            KeyEntry(text: "12", selection: [0, 0]).id("other").frame(width: 180, height: 30)
                .onChange { log += newValue.kind == "focus" ? (newValue.focused ? "in" : "out") : newValue.kind }
        "#);
        let send = |event: &[Input<'_>]| reported(id, 0., &[List(event)]);
        send(&[Int(16), Text("other"), Int(0)]);
        let (x, y) = token_point(id);
        let press = || {
            send(&[Int(0), x, y, Int(1)]);
            assert_ne!(send(&[Int(16), Null, x, y, Int(1), Bool(false)])[4] & 1, 0);
        };
        press();
        send(&[Int(21), Int(100), Int(110), Bool(false)]);
        send(&[Int(1), Int(100), Int(110), Null, Bool(false), Int(1)]);
        let cancelled = field_state(id).0;
        press();
        let reply = send(&[Int(1), x, y, Null, Bool(false), Int(1)]);
        assert_eq!((cancelled, field_state(id).0, says(&reply, "LPF1")), ("in".into(), "inout".into(), 0));
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_survives_another_list_growing_on_commit() {
        use Input::{Bool, Int, List, Null, Text};
        install_field_host();
        let id = hosted(r#"
            state log = ""
            state query = ""
            state added = false
            VStack(spacing: 0) {
                TokenField("Find", text: $query, tokens: [["id": 1, "title": "A"]]).frame(width: 180, height: 60)
                TextField("Digits", text: $log).id("other").allow("[0-9]").frame(height: 30)
                    .onChange { added = newValue == "7" }
                TokenField("More", text: $query, tokens: added ? [["id": 2, "title": "B"]] : []).frame(height: 30)
            }
        "#);
        let send = |event: &[Input<'_>]| reported(id, 0., &[List(event)]);
        send(&[Int(16), Text("other"), Int(0)]);
        send(&[Int(14), Text("7"), Int(1), Int(1)]);
        let (x, y) = token_point(id);
        send(&[Int(0), x, y, Int(1)]);
        send(&[Int(16), Null, x, y, Int(1), Bool(false)]);
        send(&[Int(1), x, y, Null, Bool(false), Int(1)]);
        assert_eq!(slot(id, 2), "true");
        assert_eq!(field_state(id), ("7".into(), "".into(), Some((0..0, Some(1)))));
        assert!(crate::free(id));
    }

    #[test]
    fn token_release_respects_tab_during_the_press() {
        use Input::{Bool, Int, Text};
        let id = token_field(1, "", "");
        send_to_field(id, &[Int(16), Text("find"), Int(0)]);
        let (x, y) = token_point(id);
        assert!(press_token_field(id, x, y));
        let first = token_editor(id);
        send_to_field(id, &[Int(5), Bool(true)]);
        let next = token_editor(id);
        assert!(!next.is_empty() && next != first);
        release_token_field(id, x, y);
        assert_eq!(token_editor(id), next);
        send_to_field(id, &[Int(16), Text("find"), Int(0)]);
        assert!(press_token_field(id, x, y));
        field_list_input(id, 0., 0., &[
            Input::List(&[Int(5), Bool(true)]),
            Input::List(&[Int(1), x, y, Input::Null, Bool(false), Int(1)]),
        ]).unwrap();
        assert_eq!(field_state(id).2, Some((0..0, None)));
        send_to_field(id, &[Int(12), Text("b")]);
        assert_eq!(field_state(id).1, "");
        assert!(crate::free(id));
    }

    #[test]
    fn a_person_added_for_the_typed_text_clears_the_query() {
        use Input::{Int, Text};

        install_field_host();
        let id = hosted(r#"
            state log = ""
            state query = ""
            state people = []
            VStack(spacing: 0) {
                TokenField("Find", text: $query, tokens: people).id("find").frame(width: 180, height: 60)
                    .onChange { log += newValue + ";"; if newValue == "eve," { people = [["id": 1, "title": "eve"]] } }
            }
        "#);
        send_to_field(id, &[Int(16), Text("find"), Int(0)]);
        send_to_field(id, &[Int(12), Text("eve,")]);
        assert_eq!(field_state(id), ("eve,;;".into(), String::new(), Some((0..0, None))));
        assert!(crate::free(id));
    }

    #[test]
    fn token_query_keeps_typing_after_a_click() {
        use Input::{Int, Text};

        let id = token_field(0, "", "");
        send_to_field(id, &[Int(16), Text("find"), Int(0)]);
        click_token_field(id, Int(160), Int(95));
        send_to_field(id, &[Int(12), Text("b")]);
        assert_eq!(field_state(id), ("change b, ".into(), "b".into(), Some((1..1, None))));
        assert!(crate::free(id));
    }

    #[test]
    fn token_query_that_declines_focus_keeps_the_other_editor() {
        use Input::{Int, Text};

        let id = token_field(0, "", ".takesFocus(false)");
        send_to_field(id, &[Int(16), Text("name"), Int(0)]);
        let editor = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        let name = editor();
        assert!(!name.is_empty());
        click_token_field(id, Int(160), Int(95));
        let after = editor();
        send_to_field(id, &[Int(12), Text("b")]);
        assert_eq!(field_state(id), (String::new(), String::new(), Some((1..1, None))));
        assert_eq!(after, name);
        assert!(crate::free(id));
    }

    #[test]
    fn token_exit_publishes_the_query_caret() {
        let ranges = ["right", "backspace"].map(|key| {
            let id = token_field(1, "al", "");
            send_to_field(id, &[Input::Int(16), Input::Text("find"), Input::Int(0)]);
            let chips = told(id, false).unwrap();
            let frame = &chips[0][7..11];
            let number = |i: usize| frame[i].parse::<f64>().unwrap();
            let x = Input::Double(number(0) + 4.);
            let y = Input::Double(number(1) + number(3) / 2.);
            assert!(click_token_field(id, x, y));
            let range = || {
                let editor = super::super::queries::query(id, &[Input::Text("editing")]).unwrap();
                let mut rest = &editor[20..];
                assert_eq!(text(&mut rest), "al");
                [(); 3].map(|_| count(&mut rest))
            };
            assert_eq!(range(), [0, 0, 0]);
            press_in_field(id, key, 0);
            assert_eq!(field_state(id).2, Some((2..2, None)));
            let published = range();
            assert!(crate::free(id));
            published
        });
        assert_eq!(ranges, [[0, 2, 2]; 2]);
    }

    #[test]
    fn token_query_after_selecting_a_chip() {
        type_after_chip(false, None);
    }

    #[test]
    fn token_query_after_removing_a_chip() {
        type_after_chip(false, Some("backspace"));
    }

    #[test]
    fn token_query_after_list_and_chip() {
        type_after_chip(true, None);
    }

    #[test]
    fn token_query_after_list_chip_and_backspace() {
        type_after_chip(true, Some("backspace"));
    }

    #[test]
    fn token_query_after_list_chip_and_query_click() {
        type_after_chip(true, Some("click"));
    }

    fn type_after_chip(from_list: bool, action: Option<&str>) {
        use Input::{Double, Int, Text};

        let id = if from_list {
            token_page(0, "", "", r#"Button("Add Ada") { people = [["id": 1, "title": "Ada"]] }.frame(width: 180, height: 30)"#)
        } else {
            token_field(1, "", "")
        };
        send_to_field(id, &[Int(16), Text("find"), Int(0)]);
        if from_list {
            click_token_field(id, Int(160), Int(150));
            assert_eq!(field_state(id).2, None);
        }
        let chips = told(id, false).unwrap();
        let frame = &chips[0][7..11];
        let number = |i: usize| frame[i].parse::<f64>().unwrap();
        let handled = click_token_field(id, Double(number(0) + 4.), Double(number(1) + number(3) / 2.));
        assert_eq!(field_state(id).2, Some((0..0, Some(1))));
        match action {
            Some("click") => { click_token_field(id, Int(160), Int(95)); }
            Some(key) => { press_in_field(id, key, 0); }
            None => {}
        }
        send_to_field(id, &[Int(12), Text("b")]);
        let log = if action == Some("backspace") { "remove 1, change b, " } else { "change b, " };
        assert_eq!(field_state(id), (log.into(), "b".into(), Some((1..1, None))));
        assert!(crate::free(id));
        assert!(handled);
    }

    #[test]
    fn a_click_between_letters_of_a_token_query_places_the_caret() {
        use Input::{Int, Text};
        for (people, query, x, at) in [("", "al", 15, 1), (r#"["id": 1, "title": "P1"]"#, "abcdefghijklmnopqrst", 150, 15)] {
            install_field_host();
            let id = hosted(&format!(r#"
                state log = ""
                state query = "{query}"
                state people = [{people}]
                ZStack(alignment: .topLeading) {{
                    TokenField("Find", text: $query, tokens: people).id("find").frame(width: 180, height: 60).onChange {{ log = newValue }}
                }}.fillWidth().fillHeight()
            "#));
            let chosen = !people.is_empty();
            send_to_field(id, &[Int(16), Text("find"), Int(0)]);
            if chosen {
                press_in_field(id, "home", 0);
                let (x, y) = token_point(id);
                click_token_field(id, x, y);
                assert_eq!(field_state(id).2, Some((0..0, Some(1))));
            }
            click_token_field(id, Int(x), Int(20));
            assert_eq!(field_state(id).2, Some((at..at, None)));
            send_to_field(id, &[Int(12), Text("b")]);
            let typed = format!("{}b{}", &query[..at], &query[at..]);
            assert_eq!(field_state(id), (typed.clone(), typed, Some((at + 1..at + 1, None))));
            assert!(crate::free(id));
        }
    }

    #[test]
    fn releasing_a_chip_outside_preserves_a_focused_code_field() {
        use Input::{Bool, Double, Int, Null, Text};

        install_field_host();
        let id = hosted(r#"
            state query = ""
            VStack(spacing: 0) {
                TokenField("Find", text: $query, tokens: [["id": 1, "title": "Ada"]]).id("find").frame(width: 180, height: 60)
                CodeField(count: 4).id("code").frame(width: 180, height: 30)
            }
        "#);
        send_to_field(id, &[Int(16), Text("code"), Int(0)]);
        let code_is_focused = || {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            guard.as_mut().unwrap().page.code_caret(None).is_some()
        };
        assert!(code_is_focused());
        let chips = told(id, false).unwrap();
        let frame = &chips[0][7..11];
        let number = |column: usize| frame[column].parse::<f64>().unwrap();
        let (x, y) = (Double(number(0) + 4.), Double(number(1) + number(3) / 2.));
        send_to_field(id, &[Int(0), x, y, Int(1)]);
        send_to_field(id, &[Int(16), Null, x, y, Int(1), Bool(false)]);
        assert!(code_is_focused());
        send_to_field(id, &[Int(1), Int(10), Int(10), Null, Bool(false), Int(1)]);
        assert!(code_is_focused());
        send_to_field(id, &[Int(0), x, y, Int(1)]);
        send_to_field(id, &[Int(16), Null, x, y, Int(1), Bool(false)]);
        send_to_field(id, &[Int(1), x, y, Null, Bool(false), Int(1)]);
        assert!(!code_is_focused());
        assert!(crate::free(id));
    }

    #[test]
    fn token_clear_keeps_the_other_editor_until_a_chip_is_chosen() {
        use Input::{Bool, Double, Int, Null, Text};

        let id = token_field(3, "", "");
        send_to_field(id, &[Int(16), Text("name"), Int(0)]);
        let editor = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        let other = editor();
        assert!(!other.is_empty());
        let chips = told(id, false).unwrap();
        let click = |clear| {
            let frame = &chips[0][7..11];
            let number = |i: usize| frame[i].parse::<f64>().unwrap();
            let x = Double(number(0) + if clear { number(2) - 14.5 } else { 4. });
            let y = Double(number(1) + number(3) / 2.);
            send_to_field(id, &[Int(0), x, y, Int(1)]);
            let flags = send_to_field(id, &[Int(16), Null, x, y, Int(1), Bool(false)]);
            assert_eq!(editor(), other);
            send_to_field(id, &[Int(1), x, y, Null, Bool(false), Int(1)]);
            assert_eq!(flags & 1 != 0, !clear);
        };
        click(true);
        assert_eq!(field_state(id).0, "remove 1, ");
        assert_eq!(editor(), other);
        click(false);
        assert!(!editor().is_empty());
        assert_ne!(editor(), other);
        press_in_field(id, "right", 0);
        assert_eq!(told(id, false).unwrap()[1][6], "Bool(true)");
        assert!(crate::free(id));
    }

    fn token_action(id: u64, index: usize, request: i64) {
        let (revision, identity, part) = token_named(id, index);
        assert_eq!(token_request(id, revision, identity, part, request).state, crate::DONE);
    }

    fn token_named(id: u64, index: usize) -> (u64, i64, u32) {
        let reply = super::super::accessibility_in(id, false, Frame { x: 0., y: 0., width: 200., height: 100. }, &[]);
        let bytes = find::<Vec<u8>>(reply.id).unwrap();
        assert!(crate::free(reply.id));
        let revision = u64::from_le_bytes(bytes[..8].try_into().unwrap());
        let end = 12 + u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        let (identity, part) = packet(&bytes[12..end], |root| {
            let item = list(*list(root)?.get(index)?)?;
            Some((integer::<i64>(item[0])?, integer::<u32>(item[1])?))
        }).unwrap();
        (revision, identity, part)
    }

    fn token_request(id: u64, revision: u64, identity: i64, part: u32, request: i64) -> crate::LoomBridgeAnswer {
        use Input::{Bool, Int, Null, Text};
        let data = written(&[Int(identity), Bool(false), Int(request), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
        let answer = accessibility_action(id, revision, part, 14, Some(&[b"LPI1", data.as_slice()].concat()));
        if answer.state == crate::DONE {
            assert!(crate::free(answer.id));
        }
        answer
    }

    #[test]
    fn token_drawing_and_speech_follow_the_host_editor() {
        use Input::{Int, List, Null, Text};
        let id = token_field(3, "", "");
        token_action(id, 0, 0);
        let path = crate::with_page_snapshot(id, |s| {
            s.session.instances().iter().take(2).flat_map(|node| [Int(node.node.0.into()), Int(0), Null]).collect::<Vec<_>>()
        }).unwrap();
        let revision = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        for (index, expected) in [(Int(1), Some(2)), (Null, None)] {
            let before = revision();
            let _ = super::super::queries::query(id, &[Text("tokenFocus"), List(&path), index]);
            let painted = crate::with_page_snapshot(id, |s| s.layout.chosen_token(1).map(|key| key.id)).unwrap();
            assert_eq!(painted, expected);
            assert!(revision() > before);
            let rows = told(id, false).unwrap();
            assert_eq!(rows.iter().position(|row| row[6] == "Bool(true)"), expected.map(|_| 1));
        }
        assert!(crate::free(id));
    }

    #[test]
    fn token_reader_reveals_the_requested_chip_and_the_input() {
        let id = token_field(24, "", "");
        let surface = [200, 100, 0, 1, 1, 8, 1, 1].map(Input::Int);
        requested(id, &[Input::Text("render"), Input::List(&surface), Input::List(&[])]);
        for (index, action) in [(23, 6), (0, 6), (24, 4)] {
            assert_eq!(told(id, false).unwrap()[index][10], "0");
            token_action(id, index, action);
            assert_ne!(told(id, false).unwrap()[index][10], "0");
        }
        assert!(crate::free(id));
    }

    #[test]
    fn token_reader_press_opens_the_editor_for_backspace() {
        let id = token_field(3, "abc", "");
        token_action(id, 1, 0);
        let editor = super::super::queries::query(id, &[Input::Text("editing")]).unwrap();
        assert!(!editor.is_empty());
        press_in_field(id, "backspace", 0);
        assert_eq!(field_state(id).0, "remove 2, ");
        assert!(crate::free(id));
    }

    #[test]
    fn token_reader_focus_returns_to_the_query_before_backspace() {
        let id = token_field(3, "", "");
        token_action(id, 0, 0);
        assert_eq!(told(id, false).unwrap()[0][6], "Bool(true)");
        token_action(id, 3, 4);
        press_in_field(id, "backspace", 0);
        assert_eq!(field_state(id).0, "");
        assert_eq!(told(id, false).unwrap()[2][6], "Bool(true)");
        assert!(crate::free(id));
    }

    #[test]
    fn a_reader_does_not_reach_a_removed_token_by_its_old_name() {
        use Input::{Int, Text};
        let id = token_field(40, "", "");
        let (_, identity, part) = token_named(id, 1);
        token_action(id, 1, 0);
        press_in_field(id, "backspace", 0);
        assert_eq!(field_state(id).0, "remove 2, ");
        let surface = [200, 100, 0, 1, 1, 8, 1, 1].map(Int);
        requested(id, &[Text("render"), Input::List(&surface), Input::List(&[])]);
        let seen = || told(id, false).unwrap().iter().map(|row| (row[6].clone(), row[10].clone())).collect::<Vec<_>>();
        let before = seen();
        let (revision, ..) = token_named(id, 0);
        for request in [6, 0] {
            token_request(id, revision, identity, part, request);
            assert_eq!(seen(), before, "{request}");
        }
        token_action(id, 28, 6);
        assert_ne!(seen(), before);
        assert!(crate::free(id));
    }

    #[test]
    fn commands_of_an_empty_text_leave_the_chosen_token() {
        use loom_runtime::controls::keyboard::COMMAND;

        for command in [Some(("a", COMMAND)), Some(("end", COMMAND)), Some(("home", 0)), None] {
            let id = token_field(3, "", "");
            token_action(id, 1, 0);
            assert_eq!(field_state(id).2.unwrap().1, Some(2), "{command:?}");
            match command {
                Some((name, flags)) => _ = type_field(id, Typed::Key { code: code(name).unwrap(), letter: Some(name), flags }),
                None => token_action(id, 3, 5),
            }
            assert_eq!(field_state(id).2.unwrap().1, None, "{command:?}");
            assert_eq!(field_state(id).0, "", "{command:?}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn pasting_only_line_breaks_keeps_the_chosen_token() {
        use loom_runtime::controls::keyboard::COMMAND;

        let id = token_field(3, "", "");
        token_action(id, 1, 0);
        for text in ["\n", "\r\n"] {
            type_field(id, Typed::Key { code: code("v").unwrap_or(0), letter: Some("v"), flags: COMMAND });
            type_field(id, Typed::Paste(text));
            let (log, query, field) = field_state(id);
            assert_eq!((log.as_str(), query.as_str(), field.unwrap().1), ("", "", Some(2)), "{text:?}");
        }
        type_field(id, Typed::Paste("a\r\nb"));
        let (log, query, field) = field_state(id);
        assert_eq!((log.as_str(), query.as_str(), field.unwrap().1), ("change a b, ", "a b", None));
        assert!(crate::free(id));
    }

    #[test]
    fn a_field_that_passes_the_focus_on_keeps_the_other_caret() {
        use Input::{Bool, Int, Null, Text};

        install_field_host();
        let id = hosted(r#"
            state query = ""
            state other = "abc"
            VStack(spacing: 0) {
                TokenField("Find", text: $query, tokens: [["id": 1, "title": "P1"], ["id": 2, "title": "P2"]])
                    .id("find").frame(width: 180, height: 60).onFocus { emit("focus") }
                TextField("Other", text: $other).id("other").frame(width: 180, height: 30)
            }
        "#);
        let (x, y) = token_point(id);
        click_token_field(id, x, y);
        send_to_field(id, &[Int(16), Text("other"), Int(0)]);
        assert_eq!(edited(id).unwrap().0, "abc");
        send_to_field(id, &[Int(12), Text("d")]);
        assert_eq!((slot_text(id, 0).as_str(), slot_text(id, 1).as_str()), ("", "abcd"));
        assert!(crate::free(id));
    }

    #[test]
    fn a_token_field_takes_the_focus_that_the_page_or_the_app_asks_for() {
        use Input::{Int, Text};

        let id = token_field(1, "ab", "");
        let find = crate::with_page_snapshot(id, |s| {
            let kind = loom_runtime::layout::tree::Kind::TokenField as u8;
            s.session.instances().iter().find(|node| node.kind == kind).unwrap().identity.0
        }).unwrap();
        for target in [Text("find"), Int(find as i64), Text("")] {
            assert_eq!(send_to_field(id, &[Int(16), Text("name"), Int(0)]), 1);
            assert_eq!(send_to_field(id, &[Int(16), target, Int(0)]), 1, "{target:?}");
            assert_eq!(field_state(id).2, Some((2..2, None)), "{target:?}");
        }
        assert_eq!(send_to_field(id, &[Int(12), Text("c")]) & 1, 1);
        assert_eq!(field_state(id), ("change abc, ".into(), "abc".into(), Some((3..3, None))));
        assert!(crate::free(id));
    }

    #[test]
    fn keys_choose_and_remove_the_tokens_of_a_field_as_in_swift() {
        use Input::{Bool, Int, Text};
        use loom_runtime::controls::keyboard::COMMAND;

        type Step<'a> = (&'a str, u32, &'a str, &'a str, std::ops::Range<usize>, Option<i64>);
        let empty: &[Step<'_>] = &[
            ("backspace", 0, "", "", 0..0, Some(3)),
            ("backspace", 0, "remove 3, ", "", 0..0, None),
            ("left", 0, "", "", 0..0, Some(2)),
            ("left", 0, "", "", 0..0, Some(1)),
            ("left", 0, "", "", 0..0, Some(1)),
            ("backspace", 0, "remove 1, ", "", 0..0, Some(2)),
            ("right", 0, "", "", 0..0, None),
            ("left", 0, "", "", 0..0, Some(2)),
            ("home", 0, "", "", 0..0, None),
            ("left", 0, "", "", 0..0, Some(2)),
            ("left", SHIFT, "", "", 0..0, None),
            ("backspace", COMMAND, "", "", 0..0, None),
            ("backspace", SHIFT, "", "", 0..0, Some(2)),
            ("x", 0, "change x, ", "x", 1..1, None),
            ("backspace", 0, "change , ", "", 0..0, None),
        ];
        let filled: &[Step<'_>] = &[
            ("backspace", 0, "change , ", "", 0..0, None),
            ("a", 0, "change a, ", "a", 1..1, None),
            ("b", 0, "change ab, ", "ab", 2..2, None),
            ("left", 0, "", "ab", 1..1, None),
            ("home", 0, "", "ab", 0..0, None),
            ("left", 0, "", "ab", 0..0, Some(3)),
            ("left", 0, "", "ab", 0..0, Some(2)),
            ("backspace", 0, "remove 2, ", "ab", 0..0, Some(3)),
            ("right", 0, "", "ab", 2..2, None),
            ("c", 0, "change abc, ", "abc", 3..3, None),
            ("home", 0, "", "abc", 0..0, None),
            ("backspace", 0, "", "abc", 0..0, Some(3)),
            ("d", 0, "change dabc, ", "dabc", 1..1, None),
        ];
        for (query, steps) in [("", empty), ("abc", filled)] {
            let id = token_field(3, query, "");
            send_to_field(id, &[Int(5), Bool(true)]);
            assert_eq!(field_state(id).2, Some((0..query.len(), None)));
            let mut seen = 0;
            for (at, &(key, flags, told, text, ref selection, chosen)) in steps.iter().enumerate() {
                if key.len() == 1 {
                    send_to_field(id, &[Int(12), Text(key)]);
                } else {
                    press_in_field(id, key, flags);
                }
                let (log, query, field) = field_state(id);
                let news = &log[std::mem::replace(&mut seen, log.len())..];
                assert_eq!((news, query.as_str(), field), (told, text, Some((selection.clone(), chosen))), "step {at}, {key}");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_token_field_without_tokens_asks_to_remove_what_stands_before_it() {
        use Input::{Int, Text};
        use loom_runtime::controls::keyboard::COMMAND;

        for (more, told) in [("", "remove nil, "), (".busy(true)", "")] {
            let id = token_field(0, "", more);
            send_to_field(id, &[Int(5), Input::Bool(true)]);
            press_in_field(id, "backspace", COMMAND);
            assert_eq!(field_state(id).0, "");
            press_in_field(id, "backspace", 0);
            assert_eq!(field_state(id).0, told);
            assert!(crate::free(id));
        }
        let id = token_field(0, "", "");
        send_to_field(id, &[Int(5), Input::Bool(true)]);
        send_to_field(id, &[Int(12), Text("a")]);
        press_in_field(id, "backspace", 0);
        assert_eq!(field_state(id).0, "change a, change , ");
        assert!(crate::free(id));
    }

    #[test]
    fn modified_keys_at_the_start_of_the_text_choose_no_token() {
        use loom_runtime::controls::keyboard::COMMAND;

        let id = token_field(3, "abc", "");
        send_to_field(id, &[Input::Int(5), Input::Bool(true)]);
        press_in_field(id, "home", 0);
        for (name, flags) in [("left", SHIFT), ("backspace", COMMAND)] {
            press_in_field(id, name, flags);
            assert_eq!(field_state(id).2.unwrap().1, None, "{name}");
        }
        assert_eq!(field_state(id).0, "");
        press_in_field(id, "left", 0);
        assert_eq!(field_state(id).2.unwrap().1, Some(3));
        assert!(crate::free(id));
    }

    #[test]
    fn return_stays_in_a_token_field_with_a_tap_as_in_swift() {
        for (more, answer) in [("", 17), (r#".onTap { log += "tap, " }"#, 1)] {
            let id = token_field(2, "", more);
            send_to_field(id, &[Input::Int(5), Input::Bool(true)]);
            press_in_field(id, "left", 0);
            assert_eq!([0, SHIFT].map(|flags| press_in_field(id, "enter", flags)), [answer; 2], "{more}");
            assert_eq!(field_state(id), (String::new(), String::new(), Some((0..0, Some(2)))));
            assert!(crate::free(id));
            let id = token_field(2, "", more);
            send_to_field(id, &[Input::Int(5), Input::Bool(true)]);
            assert_eq!(press_in_field(id, "enter", 0), answer, "{more}");
            send_to_field(id, &[Input::Int(12), Input::Text("a")]);
            assert_eq!([0, SHIFT].map(|flags| press_in_field(id, "enter", flags)), [answer; 2], "{more}");
            assert_eq!(field_state(id), ("change a, ".into(), "a".into(), Some((1..1, None))));
            assert!(crate::free(id));
        }
    }

    #[test]
    fn backspace_after_the_last_token_deletes_from_the_end_of_the_text() {
        let id = token_field(2, "abc", "");
        send_to_field(id, &[Input::Int(5), Input::Bool(true)]);
        let (x, y) = token_point(id);
        click_token_field(id, x, y);
        assert_eq!(field_state(id).2.unwrap().1, Some(1));
        for _ in 0..3 {
            press_in_field(id, "backspace", 0);
        }
        let (log, query, _) = field_state(id);
        assert_eq!((log.as_str(), query.as_str()), ("remove 1, remove 2, change ab, ", "ab"));
        assert!(crate::free(id));
    }

    #[test]
    fn a_search_opened_by_tab_closes_on_escape_as_in_swift() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let id = test_page(r#"
            state log = ""
            state find = "find"
            state name = "second"
            VStack(spacing: 0) {
                SearchField("Find", text: $find).id("find").frame(width: 200, height: 40)
                    .onChange { log = "\(log)find \(newValue), " }
                    .onFocus { log = "\(log)\(focused) \(responder) \(animated), " }
                TextField("Name", text: $name).frame(width: 200, height: 40)
            }
        "#);
        let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let mut seen = 0;
        let mut told = |event: &[Input<'_>]| {
            hosted_input(id, &surface, 0., 0., &[List(event)]).unwrap();
            if matches!(event, [Int(5), _]) {
                hosted_input(id, &surface, 0., 0., &[List(&[Int(15)])]).unwrap();
            }
            let log = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap();
            log[std::mem::replace(&mut seen, log.len())..].to_owned()
        };
        let escape = [Int(11), Text("escape"), Null, Int(0)];
        let tab = |forward| [Int(5), Bool(forward)];
        assert_eq!(told(&tab(true)), "true true true, ");
        assert_eq!(told(&[Int(12), Text("X")]), "find X, ");
        assert_eq!(told(&escape), "find , false false true, ");
        assert!(find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.focused_identity().is_none());
        assert_eq!(told(&escape), "");
        assert_eq!(told(&tab(true)), "true true true, ");
        assert_eq!(told(&[Int(12), Text("cats")]), "find cats, ");
        assert_eq!(told(&tab(true)), "true false true, ");
        assert_eq!(told(&tab(false)), "true true true, ");
        assert_eq!(told(&[Int(12), Text("dogs")]), "find dogs, ");
        assert!(crate::free(id));
    }

    struct TypedSearch {
        id: u64,
        now: f64,
        seen: usize,
    }

    impl TypedSearch {
        fn open(text: &str, taps: &str) -> Self {
            install_field_host();
            let id = hosted(&format!(r#"
                state log = ""
                state find = ""
                state name = ""
                VStack(spacing: 0) {{
                    SearchField("Search"{text}).id("find").frame(width: 180, height: 30)
                        .onChange {{ log = "\(log)[\(newValue)]" }}{taps}
                    TextField("Name", text: $name).id("name").frame(width: 180, height: 30)
                }}
            "#));
            Self { id, now: 2., seen: 0 }
        }

        fn state(&self, at: usize) -> String {
            crate::with_page_snapshot(self.id, |s| s.session.values().text(s.session.state()[at]).unwrap().to_owned()).unwrap()
        }

        fn draw(&mut self) -> [Input<'static>; 8] {
            use Input::{Double, Int, List, Null, Text};
            self.now += 0.1;
            let surface = [Int(200), Int(160), Double(self.now), Int(1), Int(1), Int(8), Null, Int(1)];
            requested(self.id, &[Text("render"), List(&surface), List(&[])]);
            surface
        }

        fn send(&mut self, event: &[Input<'_>]) -> (u8, String) {
            let surface = self.draw();
            let answer = hosted_input(self.id, &surface, 0., 0., &[Input::List(event)]).unwrap()[4];
            self.draw();
            let log = self.state(0);
            (answer, log[std::mem::replace(&mut self.seen, log.len())..].to_owned())
        }

        fn told(&mut self, event: &[Input<'_>]) -> String {
            self.send(event).1
        }

        fn typed(&mut self, text: &str) -> String {
            text.chars().map(|c| self.told(&[Input::Int(12), Input::Text(c.encode_utf8(&mut [0; 4]))])).collect()
        }

        fn field(&self) -> Option<(String, usize, usize)> {
            crate::with_page_snapshot(self.id, |s| {
                let (_, field) = s.layout.focused_field()?;
                Some((field.edit.text().to_owned(), field.edit.anchor(), field.edit.caret()))
            }).unwrap()
        }
    }

    impl Drop for TypedSearch {
        fn drop(&mut self) {
            crate::free(self.id);
        }
    }

    fn shown(text: &str, anchor: usize, caret: usize) -> Option<(String, usize, usize)> {
        Some((text.to_owned(), anchor, caret))
    }

    #[test]
    fn a_search_tells_the_page_its_query_as_in_the_swift_recording() {
        use Input::{Int, Null, Text};

        let mut page = TypedSearch::open(", text: $find", "");
        page.told(&[Int(16), Text("find"), Int(0)]);
        assert_eq!((page.typed(" "), page.field()), (String::new(), shown("", 0, 0)));
        assert_eq!((page.typed("one"), page.field()), ("[o][on][one]".into(), shown("one", 3, 3)));
        assert_eq!((page.typed(" "), page.field()), (String::new(), shown("one ", 4, 4)));
        assert_eq!(page.state(1), "one");
        assert_eq!((page.typed("two"), page.field()), ("[one t][one tw][one two]".into(), shown("one two", 7, 7)));
        page.told(&[Int(18), Int(4), Int(4)]);
        assert_eq!(page.told(&[Int(11), Int(51), Null, Int(0)]), "[onetwo]");
        assert_eq!(page.field(), shown("onetwo", 3, 3));
        assert_eq!((page.told(&[Int(13), Text("\n")]), page.field()), (String::new(), shown("onetwo", 3, 3)));
        assert_eq!((page.told(&[Int(13), Text("a\nb")]), page.field()), ("[onea btwo]".into(), shown("onea btwo", 6, 6)));
        assert_eq!(page.told(&[Int(11), Int(36), Null, Int(0)]), "");
        assert_eq!((page.told(&[Int(11), Text("escape"), Null, Int(0)]), page.field()), ("[]".into(), None));
        assert_eq!(page.state(1), "");
    }

    #[test]
    fn a_search_left_with_a_space_keeps_it_as_in_the_swift_recording() {
        use Input::{Bool, Int, List, Text};

        for by_tab in [false, true] {
            let mut page = TypedSearch::open(", text: $find", "");
            let find = [Int(16), Text("find"), Int(0)];
            page.told(&find);
            assert_eq!((page.typed("one "), page.field()), ("[o][on][one]".into(), shown("one ", 4, 4)));
            page.told(&if by_tab { vec![Int(5), Bool(true)] } else { vec![Int(16), Text("name"), Int(0)] });
            assert_eq!(page.field(), shown("", 0, 0));
            assert_eq!(page.state(1), "one");
            if by_tab {
                assert_eq!(page.told(&[Int(5), Bool(false)]), "");
                assert_eq!(page.field(), shown("one ", 0, 4));
                continue;
            }
            assert_eq!((page.told(&find), page.field()), (String::new(), shown("one ", 4, 4)));
            assert_eq!((page.typed("x"), page.field()), ("[one x]".into(), shown("one x", 5, 5)));
            requested(page.id, &[Text("send"), Int(2), List(&[Int(0), Int(1), Text("")])]);
            page.draw();
            assert_eq!(page.field(), shown("", 0, 0));
            assert_eq!((page.typed("y"), page.field()), ("[y]".into(), shown("y", 1, 1)));
        }
    }

    #[test]
    fn a_search_left_open_follows_the_text_the_page_sets() {
        use Input::{Int, List, Text};

        let mut page = TypedSearch::open(", text: $find", "");
        let find = [Int(16), Text("find"), Int(0)];
        page.told(&find);
        page.typed("one ");
        page.told(&[Int(16), Text("name"), Int(0)]);
        requested(page.id, &[Text("send"), Int(2), List(&[Int(0), Int(1), Text("two")])]);
        page.draw();
        assert_eq!((page.told(&find), page.field()), (String::new(), shown("two", 3, 3)));
    }

    #[test]
    fn a_search_without_a_slot_keeps_its_space_and_an_untouched_one_tells_nothing() {
        use Input::{Int, List, Text};

        let find = [Int(16), Text("find"), Int(0)];
        let mut page = TypedSearch::open("", "");
        page.told(&find);
        assert_eq!(page.typed("one "), "[o][on][one]");
        page.told(&[Int(16), Text("name"), Int(0)]);
        assert_eq!((page.told(&find), page.field()), (String::new(), shown("one ", 4, 4)));

        let mut page = TypedSearch::open(", text: $find", "");
        requested(page.id, &[Text("send"), Int(2), List(&[Int(0), Int(1), Text(" one")])]);
        assert_eq!((page.told(&find), page.field()), (String::new(), shown(" one", 4, 4)));
        assert_eq!((page.typed("s"), page.field()), ("[ones]".into(), shown(" ones", 5, 5)));
    }

    #[test]
    fn return_in_a_search_calls_its_action_as_in_swift() {
        use Input::{Int, Null, Text};

        let enter = [Int(11), Int(36), Null, Int(0)];
        for (taps, answer, expected) in [
            (r#".onTap { log = "\(log)tap[\(find)]" }"#, 1, "tap[one]"),
            (r#".onTap { log = "\(log)tap[\(find)]" }.busy(true)"#, 1, ""),
            ("", 17, ""),
        ] {
            let mut page = TypedSearch::open(", text: $find", taps);
            page.told(&[Int(16), Text("find"), Int(0)]);
            page.typed("one ");
            assert_eq!(page.send(&enter), (answer, expected.to_owned()), "{taps}");
            assert_eq!(page.field(), shown("one ", 4, 4));
        }
    }

    #[test]
    fn a_left_field_keeps_what_escape_and_a_leaving_handler_did_not_take() {
        use Input::{Int, List, Null, Text};

        install_field_host();
        let id = open(r#"state log = ""
            VStack { TextField("Name").frame(width: 200, height: 30).onChange { log = "\(log)\(newValue)|" } }"#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("a"));
        type_field(id, Typed::Text(" "));
        type_field(id, Typed::Key { code: 53, letter: None, flags: 0 });
        assert_eq!(slot(id, 0), "a|a |");
        crate::with_page_snapshot(id, |s| assert!(s.layout.focused_field().is_none())).unwrap();
        assert!(crate::free(id));

        let mut page = TypedSearch::open(", text: $find", r#".onFocus { log = "\(log)(\(focused) \(responder))" }"#);
        requested(page.id, &[Text("send"), Int(2), List(&[Int(0), Int(1), Text("cat")])]);
        page.told(&[Int(16), Text("find"), Int(0)]);
        requested(page.id, &[Text("send"), Int(2), List(&[Int(0), Int(1), Text("")])]);
        let surface = [Int(200), Int(160), Int(3), Int(1), Int(1), Int(8), Null, Int(1)];
        hosted_input(page.id, &surface, 0., 0., &[List(&[Int(16), Int(-1)])]).unwrap();
        page.draw();
        assert_eq!(page.state(0), "(true true)(false false)");
        assert_eq!(page.state(1), "");
        assert_eq!(page.field(), None);
        assert_eq!(told(page.id, false).unwrap()[0][13], format!("{:?}", Text("")));
    }

    #[test]
    fn a_left_search_keeps_its_text_in_its_own_row_and_a_secure_one_keeps_no_space() {
        use Input::{Bool, Double, Int, List, Null, Text};

        install_field_host();
        let id = test_page(r#"ScrollView { List(spacing: 0) { for row in range(200) key row { SearchField("Search").frame(height: 30).accessibilityLabel(str(row)).onChange { emit("change", row, newValue) } } } }"#);
        let mut now = 0.;
        let mut send = |event: &[Input<'_>]| {
            now += 1.;
            let surface = [Int(300), Int(30), Double(now), Int(1), Int(1), Int(8), Null, Int(1)];
            hosted_input(id, &surface, 100., 15., &[List(event)]).unwrap();
            hosted_input(id, &surface, 100., 15., &[List(&[Int(10)])]).unwrap();
        };
        let wheel = |dy| [Int(3), Int(100), Int(15), Int(0), Double(dy), Int(0), Int(0), Bool(true), Int(0), Bool(true)];
        let found = || told(id, false).unwrap().into_iter()
            .filter(|row| row[13] != "Text(\"\")" && row[12].starts_with("Text("))
            .map(|row| (row[12].clone(), row[13].clone())).collect::<Vec<_>>();
        let typed = [("Text(\"0\")".to_owned(), "Text(\"cat\")".to_owned())];
        send(&[Int(5), Bool(true)]);
        send(&[Int(12), Text("cat")]);
        send(&[Int(16), Int(-1)]);
        assert_eq!(found(), typed);
        for _ in 0..150 {
            send(&wheel(-20.));
            assert!(found().iter().all(|row| *row == typed[0]), "{:?}", found());
        }
        assert_eq!(wheel_scrolls(id)[0][1], 3000.);
        assert!(crate::free(id));

        let id = test_page(r#"state query = ""
            state log = ""
            VStack { SearchField("Search", text: $query).secure().id("search").frame(width: 300, height: 30).onFocus { log = "\(log)(\(focused) \(responder))" } }"#);
        let surface = [Int(300), Int(30), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let send = |event: &[Input<'_>]| { hosted_input(id, &surface, 100., 15., &[List(event)]).unwrap(); };
        send(&[Int(16), Text("search"), Int(0)]);
        for letter in ["p", "i", "n", " "] { send(&[Int(12), Text(letter)]); }
        send(&[Int(16), Int(-1)]);
        send(&[Int(10)]);
        crate::with_page_snapshot(id, |s| {
            let at = s.layout.unique_instance(s.session, "search", None).unwrap()[0].unwrap();
            assert_eq!(s.layout.content(s.session, at).unwrap().0, "pin");
        }).unwrap();
        assert!(slot(id, 1).ends_with("(true false)"), "{}", slot(id, 1));
        assert!(crate::free(id));
    }

    #[test]
    fn a_bare_search_clears_in_its_trailing_padding() {
        use Input::{Bool, Int, List, Null};

        install_field_host();
        let surface = [Int(300), Int(30), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let id = test_page(r#"state query = "cat"
            VStack { SearchField("Search", text: $query, chrome: false).padding(trailing: 50).frame(width: 300, height: 30) }"#);
        hosted_input(id, &surface, 0., 0., &[List(&[Int(10)])]).unwrap();
        hosted_input(id, &surface, 260., 15., &[List(&[Int(0), Int(260), Int(15), Int(1)])]).unwrap();
        hosted_input(id, &surface, 260., 15., &[List(&[Int(1), Int(260), Int(15), Null, Bool(false)])]).unwrap();
        assert_eq!(slot(id, 0), "");
        assert!(crate::free(id));
    }

    #[test]
    fn the_spinner_cancels_a_search_and_the_cross_of_a_left_loading_one_clears_then_closes() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let surface = [Int(300), Int(30), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        for loading in [false, true] {
            let id = hosted(&format!(r#"state query = "cat"
                state log = ""
                VStack {{ SearchField("Search", text: $query).id("search").loading({loading}).frame(width: 300, height: 30)
                    .onFocus {{ log = "\(log)(\(focused) \(responder))" }} }}"#));
            let send = |x: i64, y: i64, event: &[Input<'_>]| {
                hosted_input(id, &surface, x as f64, y as f64, &[List(event)]).unwrap();
                requested(id, &[Text("render"), List(&surface), List(&[])]);
            };
            send(0, 0, &[Int(10)]);
            let click = |x: i64, y: i64| {
                send(x, y, &[Int(0), Int(x), Int(y), Int(1)]);
                send(x, y, &[Int(1), Int(x), Int(y), Null, Bool(false)]);
            };
            let leave = || send(0, 0, &[Int(16), Int(-1)]);
            let open = || crate::with_page_snapshot(id, |s| s.layout.focused_field().is_some()).unwrap();
            send(0, 0, &[Int(16), Text("search"), Int(0)]);
            leave();
            if loading {
                click(271, 4);
                assert_eq!(slot(id, 0), "cat");
                leave();
            }
            let told = slot(id, 1);
            click(282, 15);
            assert_eq!((slot(id, 0), slot(id, 1), open()), (String::new(), told.clone(), false), "{loading}");
            click(282, 15);
            assert_eq!((slot(id, 1), open()), (format!("{told}(false false)"), false), "{loading}");
            assert!(crate::free(id));
        }
        let id = test_page(r#"state query = "cat" VStack { SearchField("Search", text: $query).loading(true).frame(width: 300, height: 30) }"#);
        let click = || for event in [&[Int(0), Int(282), Int(15), Int(1)][..], &[Int(1), Int(282), Int(15), Null, Bool(false)]] {
            hosted_input(id, &surface, 282., 15., &[List(event)]).unwrap();
        };
        let open = || crate::with_page_snapshot(id, |s| s.layout.focused_field().is_some()).unwrap();
        hosted_input(id, &surface, 0., 0., &[List(&[Int(5), Bool(true)])]).unwrap();
        assert!(open());
        click();
        assert_eq!((slot(id, 0), open()), (String::new(), true));
        click();
        assert!(!open());
        assert!(crate::free(id));
    }

    #[test]
    fn a_spoken_press_opens_a_search_and_spoken_and_pasted_line_breaks_leave_one_space_each() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let act = |id, request, given| {
            let rows = told(id, false).unwrap();
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            let data = written(&[Int(identity), Bool(false), Int(request), Null, Text(given), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            let answer = accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            if answer.state == crate::DONE { assert!(crate::free(answer.id)); }
            answer.state == crate::DONE
        };
        let presses = |id| told(id, false).unwrap()[0][3].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse::<u32>().unwrap() & 1 << 5 != 0;
        let value = |id| crate::with_page_snapshot(id, |s| s.layout.focused_field().map(|(_, field)| field.edit.text().to_owned())).unwrap();

        let id = open(r#"state query = ""
            state log = ""
            VStack { SearchField("Search", text: $query).frame(width: 200, height: 30).onTap { log = "\(log)submit" } }"#);
        assert!(presses(id));
        assert!(act(id, 0, ""));
        assert_eq!(value(id).as_deref(), Some(""));
        assert!(!presses(id));
        assert_eq!(slot(id, 1), "");
        type_field(id, Typed::Key { code: 36, letter: None, flags: 0 });
        assert_eq!(slot(id, 1), "submit");
        assert!(crate::free(id));

        let id = open(r#"state query = "old" VStack { SearchField("Search", text: $query).frame(width: 200, height: 30) }"#);
        assert!(act(id, 5, "pass\r\ncode\n"));
        assert_eq!((value(id).as_deref(), slot(id, 0).as_str()), (Some("pass code "), "pass code"));
        assert!(crate::free(id));

        let mut page = TypedSearch::open(", text: $find", "");
        page.told(&[Int(16), Text("find"), Int(0)]);
        page.told(&[Int(13), Text("one\r\ntwo\n\nthree\n")]);
        assert_eq!(page.field(), shown("one two  three ", 15, 15));
        page.told(&[Int(18), Int(0), Int(15)]);
        page.told(&[Int(13), Text("four\n\nfive\n")]);
        assert_eq!(page.field(), shown("four  five ", 11, 11));
        assert_eq!(page.state(1), "four  five");
    }

    #[test]
    fn hosted_field_limits_paste_at_a_character_boundary() {
        let id = open(r#"state name = ""
            TextField("Name", text: $name).limit(7)"#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("e"));
        type_field(id, Typed::Paste("\u{301}👩‍👧z"));
        crate::with_page_snapshot(id, |s| {
            let edit = &s.layout.active_field(0).unwrap().edit;
            assert_eq!(edit.text(), "e\u{301}👩‍👧");
            assert_eq!(edit.caret(), 7);
        }).unwrap();
        assert!(crate::free(id));
    }

    fn shown_edit(id: u64) -> (String, usize) {
        crate::with_page_snapshot(id, |s| {
            let edit = &s.layout.focused_field().unwrap().1.edit;
            (edit.text().to_owned(), edit.caret())
        })
        .unwrap()
    }

    fn typed_over(own: &str, options: &str, inputs: &[Typed<'_>]) -> (String, usize) {
        let id = open(&format!(
            "state own = \"{own}\"\nTextField(\"Name\", text: $own){options}"
        ));
        type_field(id, Typed::Focus(Some(0), None));
        for input in inputs {
            type_field(id, *input);
        }
        let shown = shown_edit(id);
        let stored = crate::with_page_snapshot(id, |s| {
            s.session
                .values()
                .text(s.session.state()[0])
                .unwrap()
                .to_owned()
        })
        .unwrap();
        assert_eq!(stored, shown.0);
        assert!(crate::free(id));
        shown
    }

    #[test]
    fn a_text_of_the_document_longer_than_the_limit_can_be_replaced_and_does_not_grow() {
        let all = Typed::Select([0, 6]);
        let marked = Typed::Marked {
            text: "uvwxyz1",
            start: 7,
            end: 7,
        };
        for (name, inputs, text, caret) in [
            ("same text", &[all, Typed::Text("abcdef")][..], "abcdef", 6),
            ("typing", &[all, Typed::Text("uvwxyz1")], "uvwxyz", 6),
            ("paste", &[all, Typed::Paste("uvwxyz1")], "uvwxyz", 6),
            (
                "replace",
                &[Typed::Replace {
                    range: [0, 6],
                    text: "uvwxyz1",
                    marked: None,
                }],
                "uvwxyz",
                6,
            ),
            (
                "a part",
                &[Typed::Select([1, 3]), Typed::Text("xyz")],
                "axyzde",
                4,
            ),
            ("composition", &[all, marked, Typed::Unmark], "uvwxyz", 6),
            ("at the end", &[Typed::Text("g")], "abcdef", 6),
            (
                "after a deletion",
                &[
                    Typed::Replace {
                        range: [5, 6],
                        text: "",
                        marked: None,
                    },
                    Typed::Text("gh"),
                ],
                "abcde",
                5,
            ),
            (
                "after a short text",
                &[all, Typed::Text("xy"), Typed::Text("zab")],
                "xyz",
                3,
            ),
        ] {
            assert_eq!(
                typed_over("abcdef", ".limit(3)", inputs),
                (text.to_owned(), caret),
                "{name}"
            );
        }
    }

    #[test]
    fn a_field_over_its_limit_cuts_the_end_and_keeps_whole_characters() {
        for (limit, own, at, typed, text, caret) in [
            (4, "", 0, "123456", "1234", 4),
            (4, "234", 0, "19", "1923", 2),
            (3, "ab", 2, "cd", "abc", 3),
            (2, "", 0, "ab👩‍👩‍👧", "ab", 2),
            (6, "yz", 0, "👍🏽x", "👍🏽xy", 5),
        ] {
            let inputs = [Typed::Select([at, at]), Typed::Text(typed)];
            assert_eq!(
                typed_over(own, &format!(".limit({limit})"), &inputs),
                (text.to_owned(), caret),
                "{typed}"
            );
        }
        let all = [Typed::Select([0, 99]), Typed::Text("👍🏽👍🏽👍🏽x")];
        assert_eq!(
            typed_over("👩‍👩‍👧be\u{301}", ".limit(2)", &all),
            ("👍🏽👍🏽".into(), 8)
        );
    }

    #[test]
    fn a_limit_follows_a_text_set_by_the_document_and_undo_brings_back_a_longer_one() {
        use loom_runtime::controls::keyboard::{COMMAND, SHIFT};
        let id = open("state own = \"ab\"\nTextField(\"Name\", text: $own).limit(3)");
        type_field(id, Typed::Focus(Some(0), None));
        update_first_slot(id, Input::Text("abcdefgh"));
        type_field(id, Typed::Select([0, 8]));
        type_field(id, Typed::Text("123456789"));
        assert_eq!(shown_edit(id).0, "12345678");
        let undo = Typed::Key {
            code: 6,
            letter: Some("z"),
            flags: COMMAND,
        };
        type_field(id, undo);
        assert_eq!(shown_edit(id).0, "abcdefgh");
        type_field(
            id,
            Typed::Key {
                code: 6,
                letter: Some("z"),
                flags: COMMAND | SHIFT,
            },
        );
        assert_eq!(shown_edit(id).0, "12345678");
        type_field(id, undo);
        type_field(id, Typed::Select([8, 8]));
        type_field(id, Typed::Text("i"));
        assert_eq!(shown_edit(id).0, "abcdefgh");
        update_first_slot(id, Input::Text("a"));
        type_field(id, Typed::Select([1, 1]));
        type_field(id, Typed::Text("bcd"));
        assert_eq!(shown_edit(id).0, "abc");
        assert!(crate::free(id));
    }

    #[test]
    fn a_word_moves_inside_a_text_longer_than_the_limit() {
        install_field_host();
        let moved = |options: &str| {
            let id = open(&format!(
                "state own = \"alpha beta\"\nTextField(\"Name\", text: $own){options}.frame(width: 200, height: 50)"
            ));
            press_word(id);
            let point = Point { x: 199., y: 25. };
            {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                assert!(
                    guard
                        .as_mut()
                        .unwrap()
                        .page
                        .typing()
                        .unwrap()
                        .lift_text(point)
                );
            }
            type_field(
                id,
                Typed::Drop {
                    point,
                    offset: None,
                    flags: 0,
                },
            );
            let shown = shown_edit(id).0;
            assert!(crate::free(id));
            shown
        };
        assert_ne!(moved(""), "alpha beta");
        assert_eq!(moved(".limit(3)"), moved(""));
    }

    #[test]
    fn only_a_tall_text_field_takes_a_line_break() {
        use loom_runtime::controls::keyboard::SHIFT;
        install_field_host();
        let broken = |field: &str, input: Typed<'_>| {
            let id = hosted(&format!(
                "state own = \"a\"\n{field}.frame(width: 180, height: 80)"
            ));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Select([1, 1]));
            let answer = type_field(id, input);
            let shown = shown_edit(id).0;
            assert!(crate::free(id));
            (answer, shown)
        };
        let enter = Typed::Key {
            code: 36,
            letter: None,
            flags: SHIFT,
        };
        for input in [enter, Typed::Paste("b\nc")] {
            let tall = r#"TextField("Note", text: $own).lineLimit(2)"#;
            assert!(broken(tall, input).1.contains('\n'));
            for field in [
                r#"SearchField("Find", text: $own)"#,
                r#"TokenField("People", text: $own, tokens: [])"#,
            ] {
                let single = broken(field, input);
                assert!(!single.1.contains('\n'), "{field}");
                assert_eq!(
                    broken(&format!("{field}.lineLimit(2)"), input),
                    single,
                    "{field}"
                );
            }
        }
    }

    #[test]
    fn hosted_field_filters_typing_and_paste_before_counting() {
        let id = open(r#"state digits = ""
            TextField("Digits", text: $digits).allow("[0-9]").limit(3)"#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("a"));
        type_field(id, Typed::Text("1"));
        type_field(id, Typed::Paste("b2"));
        type_field(id, Typed::Paste("٢34"));
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.active_field(0).unwrap().edit.text(), "123");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_masks_each_character_and_never_exports_the_selection() {
        use loom_runtime::controls::keyboard::COMMAND;
        let id = open(r#"state pin = ""
            TextField("Password", text: $pin).secure()"#);
        assert_eq!(type_field(id, Typed::Focus(Some(0), None)), 1);
        type_field(id, Typed::Marked { text: "x", start: 1, end: 1 });
        crate::with_page_snapshot(id, |s| {
            let edit = &s.layout.active_field(0).unwrap().edit;
            assert!(edit.text().is_empty() && !edit.multiline);
        }).unwrap();
        assert_eq!(type_field(id, Typed::Text("e\u{301}👩‍👧")), 5);
        type_field(id, Typed::Caret { offset: 1, clicks: 1 });
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.active_field(0).unwrap().edit.caret(), 1);
        }).unwrap();
        type_field(id, Typed::Key { code: 119, letter: None, flags: 0 });
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.active_field(0).unwrap().edit.caret(), 2);
        }).unwrap();
        for (code, letter) in [(0, "a"), (8, "c"), (7, "x")] {
            assert_eq!(type_field(id, Typed::Key { code, letter: Some(letter), flags: COMMAND }), 1);
        }
        crate::with_page_snapshot(id, |s| {
            let edit = &s.layout.active_field(0).unwrap().edit;
            assert!(edit.text() == "••" && edit.selection() == (0..2));
            assert!(s.access.iter().any(|node| node.label == "Password" && node.value.is_none()));
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_swipes_keep_their_ids_until_the_offer_changes() {
        use Input::{Bool, Int, List, Text};
        for mode in [14, 15] {
            let id = hosted(r#"state read = "one"
                Rect().frame(width: 100, height: 50).onTap { }.accessibility("Chat")
                    .reveal(leading: [["id": read, "title": "Read"]]) { emit("swipe", action); read = "all" }"#);
            let (revision, identity) = crate::with_page_snapshot(id, |s| (s.revision, s.session.instances()[0].identity.0 as i64)).unwrap();
            let press = |revision, key| {
                let offer = [Text(key), Text("Read")];
                let data = if mode == 14 {
                    written(&[Int(identity), Bool(false), Int(7), Int(0), List(&[List(&offer)]), Int(0), Int(0), Int(200), Int(100), Int(0)])
                } else {
                    written(&[Int(identity), Bool(false), Int(0)])
                };
                accessibility_action(id, revision, 0, mode, Some(&[b"LPI1", data.as_slice()].concat()))
            };
            let delivered = |answer: super::super::LoomBridgeAnswer, key: &[u8]| {
                assert_eq!(answer.state, crate::DONE);
                let bytes = find::<Vec<u8>>(answer.id).unwrap();
                assert_eq!(bytes.windows(5).filter(|v| *v == b"swipe").count(), 1);
                assert!(bytes.windows(key.len()).any(|v| v == key));
                assert!(crate::free(answer.id));
            };
            delivered(press(revision, "one"), b"one");
            assert_eq!(press(revision, "one").reason, super::super::Reason::Stale as u32);
            let fresh = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            delivered(press(fresh, "all"), b"all");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn an_offered_action_is_chosen_by_a_whole_number_inside_the_list() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(r#"state picked = -1
            Text("Message").accessibilityAction(["Read", "Pin", "Mute", "Delete"]) { picked = action }"#);
        let rows = told(id, false).unwrap();
        let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let names = [Text("Read"), Text("Pin"), Text("Mute"), Text("Delete")];
        let act = |value| {
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let data = written(&[Int(identity), Bool(false), Int(7), value, List(&names), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        for value in [Double(-1.), Double(0.5), Double(4.), Double(f64::NAN), Double(f64::INFINITY), Null] {
            assert_eq!(act(value).state, crate::REFUSED);
        }
        assert_eq!(slot(id, 0), "-1");
        for index in 0..4 {
            assert!(told(id, false).is_some());
            let answer = act(Double(f64::from(index)));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            assert_eq!(slot(id, 0), index.to_string());
        }
        assert!(crate::free(id));
    }

    #[test]
    fn an_unchanged_name_does_not_authorize_a_different_action() {
        use Input::{Bool, Int, List, Text};
        let id = hosted(r#"state picked = -1
            state first = true
            Text("Message").accessibilityAction([first ? "Read" : "", first ? "" : "Read"]) { picked = action; first = false }"#);
        let rows = told(id, false).unwrap();
        let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let act = |revision| {
            let data = written(&[Int(identity), Bool(false), Int(7), Int(0), List(&[Text("Read")]), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let read = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let old = read();
        let ok = act(old);
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        assert_eq!(slot(id, 0), "0");
        let stale = act(old);
        assert_eq!((stale.state, stale.reason), (crate::REFUSED, super::super::Reason::Stale as u32));
        assert!(told(id, false).is_some());
        let fresh = act(read());
        assert_eq!(fresh.state, crate::DONE);
        assert!(crate::free(fresh.id));
        assert_eq!(slot(id, 0), "1");
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_steps_continue_only_on_the_original_control() {
        use Input::{Bool, Int, Null, Text};
        let id = hosted(r#"state one = 0
            state two = 0
            VStack(spacing: 0) {
                Slider(value: $one, min: 0, max: 5, step: 1).accessibilityLabel("Level")
                Slider(value: $two, min: 0, max: 5, step: 1).accessibilityLabel("Level")
            }"#);
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 2);
        let read = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let first = read();
        let adjust = |revision, index: usize, part, sensitive, direction| {
            let identity = rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            let data = written(&[Int(identity), Bool(sensitive), Int(direction), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            let answer = accessibility_action(id, revision, part, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            if answer.state == crate::DONE {
                assert!(crate::free(answer.id));
                true
            } else {
                assert_eq!(answer.reason, super::super::Reason::Stale as u32);
                false
            }
        };
        assert!(adjust(first, 0, 0, false, 2));
        assert_ne!(first, read());
        assert!(!adjust(first, 1, 0, false, 2));
        assert!(!adjust(first, 0, 1, false, 2));
        assert!(!adjust(first, 0, 0, true, 2));
        assert!(!adjust(first, 0, 0, false, 0));
        assert!(adjust(first, 0, 0, false, 2));
        assert!(adjust(first, 0, 0, false, 3));
        assert!(adjust(read(), 1, 0, false, 2));
        assert!(!adjust(first, 0, 0, false, 2));
        let rows = told(id, false).unwrap();
        assert_eq!(rows[0][11], rows[1][11]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_reader_presses_a_page_that_only_moved_since_it_was_told() {
        use Input::{Bool, Int, Null, Text};
        let id = crate::page::host::tests::hosted_surface(&test_document(r#"state count = 0
            VStack(spacing: 0) {
                Rect().fill(.red).frame(width: 20, height: 20).keyframes(x: [0, 40], duration: 1, repeat: true)
                Rect().frame(width: 100, height: 20).accessibility("Add", role: "button").onTap { count = count + 1 }
                Text("\(count)")
            }"#), 1, 4096);
        let later = |seconds: f64| {
            let time = [&b"LPI0"[..], &seconds.to_le_bytes()].concat();
            assert_eq!(crate::page::step(id, Some(&time), Output::Advance).state, crate::DONE);
        };
        let read = || {
            let rows = told(id, false).unwrap();
            let add = rows.iter().find(|row| row[12] == format!("{:?}", Text("Add"))).unwrap();
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            (revision, add[0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse::<i64>().unwrap())
        };
        let press = |(revision, identity), seconds, sensitive| {
            let data = written(&[Int(identity), Bool(sensitive), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Input::Double(seconds)]);
            let answer = accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            if answer.state == crate::DONE { assert!(crate::free(answer.id)); }
            answer.reason
        };
        let stale = super::super::Reason::Stale as u32;
        later(0.05);
        let older = read();
        later(0.1);
        let first = read();
        later(0.2);
        later(0.3);
        assert_eq!(press(older, 0.3, false), stale);
        assert_eq!(press(first, 0.3, true), stale);
        assert_ne!(first.0, crate::with_page_snapshot(id, |s| s.revision).unwrap());
        assert_eq!(press(first, 0.3, false), 0);
        assert_eq!(press(first, 0.3, false), stale);
        assert!(told(id, false).unwrap().iter().any(|row| row[12] == format!("{:?}", Text("1"))));
        later(0.4);
        assert_eq!(press(first, 0.4, false), super::super::Reason::Stale as u32);
        let second = read();
        later(0.5);
        assert_eq!(press(second, 0.5, false), 0);
        assert_eq!(press(first, 0.5, false), super::super::Reason::Stale as u32);
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_edits_check_the_revision_part_and_sensitivity_before_delivery() {
        use Input::{Bool, Int, Null, Text};
        install_field_host();
        let id = open(r#"state draft = "a😀b"
            VStack {
                TextField("Message", text: $draft).frame(width: 120, height: 28).onChange { emit("edited") }
                KeyEntry(text: "hidden value", selection: [0, 0]).accessibility(role: "sensitive")
            }"#);
        let tree = |sensitive| {
            let reply = super::super::accessibility_in(id, sensitive, Frame { x: 0., y: 0., width: 200., height: 100. }, &[]);
            let bytes = find::<Vec<u8>>(reply.id).unwrap();
            assert!(crate::free(reply.id));
            bytes
        };
        let visible = tree(false);
        assert!(!visible.windows(12).any(|v| v == b"hidden value"));
        assert!(tree(true).windows(12).any(|v| v == b"hidden value"));
        let revision = u64::from_le_bytes(visible[..8].try_into().unwrap());
        let packet_end = |tree: &[u8]| 12 + u32::from_le_bytes(tree[8..12].try_into().unwrap()) as usize;
        let (identity, part) = packet(&visible[12..packet_end(&visible)], |root| {
            let field = list(*list(root)?.first()?)?;
            Some((integer::<i64>(field[0])?, integer::<u32>(field[1])?))
        }).unwrap();
        let change = |revision, part| {
            let data = written(&[Int(identity), Bool(false), Int(5), Null, Text("new"), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, revision, part, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        assert_eq!(change(revision, part + 1).state, crate::REFUSED);
        let edited = change(revision, part);
        let bytes = find::<Vec<u8>>(edited.id).unwrap();
        assert_eq!(bytes.windows(6).filter(|v| *v == b"edited").count(), 1);
        assert!(crate::free(edited.id));
        assert_eq!(change(revision, part).reason, super::super::Reason::Stale.refused().reason);
        let after = tree(false);
        assert!(after.len() > packet_end(&after));
        let focused = packet(&after[12..packet_end(&after)], |root| {
            let field = list(*list(root)?.first()?)?;
            Some(matches!(field[13], Text("new")) && matches!(field.get(16), Some(Bool(true))))
        });
        assert_eq!(focused, Some(true));
        assert!(crate::free(id));
    }

    #[test]
    fn a_spoken_row_refuses_a_press_and_a_command_from_before_a_change() {
        use Input::{Bool, Int, Text};
        let id = hosted(r#"state count = 0
            state heard = 0
            VStack(spacing: 0) {
                Button("Add") { count = count + 1 }.frame(width: 120, height: 30)
                Button("Row") { heard = heard + 1 }.accessibilityAction([count == 0 ? "Old" : "New"]) { heard = heard + 1 }.frame(width: 120, height: 30)
                Text("\(count)")
            }"#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let perform = |revision, label, mode, req| {
            let row = rows.iter().find(|row| row[12] == format!("{:?}", Text(label))).unwrap();
            let identity: i64 = row[0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            let data = written(&[Int(identity), Bool(false), Int(req)]);
            let answer = accessibility_action(id, revision, 0, mode, Some(&[b"LPI1", data.as_slice()].concat()));
            if answer.state == crate::DONE { assert!(crate::free(answer.id)); }
            answer.reason
        };
        assert_eq!(perform(first, "Add", 16, 0), 0);
        let stale = super::super::Reason::Stale as u32;
        assert_eq!(perform(first, "Row", 16, 0), stale);
        assert_eq!(perform(first, "Row", 15, 0), stale);
        assert_eq!(slot(id, 1), "0");
        assert!(crate::free(id));
    }

    #[test]
    fn a_spoken_row_of_a_page_without_frames_refuses_a_command_from_before_a_change() {
        use Input::{Bool, Int, Text};
        let source = r#"state name = "Old"
            state heard = 0
            VStack {
                Rect().frame(width: 120, height: 30).accessibilityLabel("Row").accessibilityAction([name]) { heard = heard + 1 }
                Rect().frame(width: 40, height: 40).particles(style: "spoiler", stationary: true, revealed: false)
            }"#;
        let id = crate::page::host::tests::hosted_surface(&test_document(source), 1, 8192);
        let perform = || {
            let rows = told(id, false).unwrap();
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            move || {
                let data = written(&[Int(identity), Bool(false), Int(0)]);
                let answer = accessibility_action(id, revision, 0, 15, Some(&[b"LPI1", data.as_slice()].concat()));
                if answer.state == crate::DONE { assert!(crate::free(answer.id)); }
                answer.reason
            }
        };
        let before = perform();
        requested(id, &[Text("send"), Input::Double(1.), Input::List(&[Int(0), Int(0), Text("New")])]);
        assert_eq!(before(), super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 1), "0");
        assert_eq!(perform()(), 0);
        assert_eq!(slot(id, 1), "1");
        assert!(crate::free(id));
    }

    #[test]
    fn several_actions_from_one_reading_adjust_and_run_commands() {
        use Input::{Bool, Int};
        let id = hosted(r#"state v = 0.5
            state heard = 0
            VStack(spacing: 0) {
                Slider(value: $v, step: 0.1).frame(width: 120, height: 30)
                Rect().frame(width: 120, height: 30).accessibilityLabel("Row").accessibilityAction(["Ping"]) { heard = heard + 1 }
            }"#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let perform = |index: usize, mode, req| {
            let identity: i64 = rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            let data = written(&[Int(identity), Bool(false), Int(req)]);
            let answer = accessibility_action(id, first, 0, mode, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE, "index={index} mode={mode} req={req} reason={}", answer.reason);
            assert!(crate::free(answer.id));
        };
        perform(0, 16, 2);
        perform(0, 16, 2);
        assert!(slot(id, 0).starts_with("0.7"), "{}", slot(id, 0));
        assert!(crate::free(id));

        let id = hosted(r#"state heard = 0
            Rect().frame(width: 120, height: 30).accessibilityLabel("Row").accessibilityAction(["Ping"]) { heard = heard + 1 }"#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        for _ in 0..2 {
            let data = written(&[Int(identity), Bool(false), Int(0)]);
            let answer = accessibility_action(id, first, 0, 15, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE, "reason={}", answer.reason);
            assert!(crate::free(answer.id));
        }
        assert_eq!(slot(id, 0), "2");
        assert!(crate::free(id));
    }

    #[test]
    fn a_spoken_row_refuses_a_protected_or_disabled_view() {
        use Input::{Bool, Int, Text};
        let id = hosted(r#"state heard = 0
            VStack(spacing: 0) {
                Button("Card") { heard = heard + 1 }.accessibility(role: "sensitive").accessibilityAction(["Show"]) { heard = heard + 1 }.frame(width: 120, height: 20)
                Button("Off") { heard = heard + 1 }.accessibilityAction(["Show"]) { heard = heard + 1 }.disabled(true).frame(width: 120, height: 20)
                Button("Busy") { heard = heard + 1 }.busy(true).frame(width: 120, height: 20)
            }"#);
        let rows = told(id, true).unwrap();
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        for (label, sensitive) in [("Card", false), ("Off", false), ("Busy", false)] {
            let row = rows.iter().find(|row| row[12] == format!("{:?}", Text(label))).unwrap();
            let identity: i64 = row[0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            for (mode, req) in [(16, 0), (16, 2), (15, 0)] {
                let data = written(&[Int(identity), Bool(sensitive), Int(req)]);
                let answer = accessibility_action(id, revision, 0, mode, Some(&[b"LPI1", data.as_slice()].concat()));
                assert_ne!(answer.state, crate::DONE, "{label} mode={mode} req={req}");
            }
        }
        assert_eq!(slot(id, 0), "0");
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_unchanged_actions_continue_across_the_same_reading() {
        use Input::{Bool, Int, Null, Text};
        install_field_host();
        let id = hosted(r#"
            VStack(spacing: 0) {
                Button("One").frame(width: 120, height: 30).onTap { emit("one") }
                Button("Two").frame(width: 120, height: 30).onTap { emit("two") }
                TextField("Inner").frame(width: 120, height: 30)
            }
        "#);
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 3);
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity = |index: usize| -> i64 {
            rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap()
        };
        let perform = |mode, index, req| {
            let data = if mode == 14 {
                written(&[Int(identity(index)), Bool(false), Int(req), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)])
            } else {
                written(&[Int(identity(index)), Bool(false), Int(req)])
            };
            accessibility_action(id, first, 0, mode, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        for (mode, index, req, heard) in [
            (14, 2, 4, None),
            (14, 0, 0, Some(&b"one"[..])),
            (14, 1, 0, Some(&b"two"[..])),
            (14, 1, 6, None),
            (16, 0, 0, Some(&b"one"[..])),
            (16, 1, 0, Some(&b"two"[..])),
        ] {
            let answer = perform(mode, index, req);
            assert_eq!(answer.state, crate::DONE, "mode={mode} index={index} req={req} reason={}", answer.reason);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            if let Some(expected) = heard {
                assert!(bytes.windows(expected.len()).any(|v| v == expected));
            }
            assert!(crate::free(answer.id));
        }
        assert!(crate::free(id));

        let picker = hosted(r#"
            state time = ["hours": 23, "minutes": 0]
            TimePicker(time: time).frame(width: 120, height: 30).onChange { time = newValue }
        "#);
        let rows = told(picker, false).unwrap();
        let rev = crate::with_page_snapshot(picker, |s| s.revision).unwrap();
        let pid: i64 = rows[1][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let step = |part, direction| {
            let data = written(&[Int(pid), Bool(false), Int(direction), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(picker, rev, part, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        for (part, direction) in [(1, 2), (2, 3)] {
            let answer = step(part, direction);
            assert_eq!(answer.state, crate::DONE, "part={part} dir={direction} reason={}", answer.reason);
            assert!(crate::free(answer.id));
        }
        let after = slot(picker, 0);
        assert!(after.contains("hours") && after.contains("0") && after.contains("59"), "{after}");
        assert!(crate::free(picker));
    }

    #[test]
    fn spoken_unchanged_actions_survive_redraw_and_motion_checks() {
        use Input::{Bool, Double, Int, List, Null, Text};
        install_field_host();
        let id = hosted(r#"
            VStack(spacing: 0) {
                Button("One").frame(width: 120, height: 30).onTap { emit("one") }
                Button("Two").frame(width: 120, height: 30).onTap { emit("two") }
                TextField("Inner").frame(width: 120, height: 30)
            }
        "#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity = |index: usize| -> i64 {
            rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap()
        };
        let perform = |index, req| {
            let data = written(&[Int(identity(index)), Bool(false), Int(req), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, first, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let focus = perform(2, 4);
        assert_eq!(focus.state, crate::DONE);
        assert!(crate::free(focus.id));
        let motion = super::super::motion(id);
        assert_eq!(motion.state, crate::DONE);
        assert!(crate::free(motion.id));
        assert!(super::super::queries::query(id, &[Text("editing")]).is_some());
        let surface = [Int(200), Int(100), Double(0.1), Int(1), Int(1), Int(0), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface), List(&[])]);
        let press = perform(0, 0);
        assert_eq!(press.state, crate::DONE, "reason={}", press.reason);
        let bytes = find::<Vec<u8>>(press.id).unwrap();
        assert!(bytes.windows(3).any(|v| v == b"one"));
        assert!(crate::free(press.id));
        let motion = super::super::motion(id);
        assert_eq!(motion.state, crate::DONE);
        assert!(crate::free(motion.id));
        let surface = [Int(200), Int(100), Double(0.2), Int(1), Int(1), Int(0), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface), List(&[])]);
        let second = perform(1, 0);
        assert_eq!(second.state, crate::DONE, "reason={}", second.reason);
        let bytes = find::<Vec<u8>>(second.id).unwrap();
        assert!(bytes.windows(3).any(|v| v == b"two"));
        assert!(crate::free(second.id));
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_actions_stop_when_a_row_is_replaced() {
        use Input::{Bool, Int, List, Null, Text};
        let id = hosted(r#"
            state rows = [1, 2]
            state count = 0
            VStack(spacing: 0) {
                Button("Ping").frame(width: 100, height: 20).onTap { emit("ping") }
                for row in rows key row {
                    Button("Row").frame(width: 100, height: 20).onTap {
                        if row == 1 { rows = [3, 2] } else { count += row }
                    }
                }
            }
        "#);
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 3);
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity = |index: usize| -> i64 {
            rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap()
        };
        let press = |revision, index| {
            let data = written(&[Int(identity(index)), Bool(false), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let ok = press(first, 0);
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        let replaced = press(first, 1);
        assert_eq!(replaced.state, crate::DONE);
        assert!(crate::free(replaced.id));
        let stale = press(first, 2);
        assert_eq!(stale.state, crate::REFUSED);
        assert_eq!(stale.reason, super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 1), "0");

        let second = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let ping = press(second, 0);
        assert_eq!(ping.state, crate::DONE);
        assert!(crate::free(ping.id));
        requested(id, &[Text("send"), Int(1), List(&[Int(0), Int(0), List(&[Int(4), Int(2)])])]);
        let after_send = press(second, 2);
        assert_eq!(after_send.state, crate::REFUSED);
        assert_eq!(after_send.reason, super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 1), "0");
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_actions_stop_when_an_element_disappears() {
        use Input::{Bool, Int, List, Null, Text};
        let id = hosted(r#"
            state shown = true
            state count = 0
            VStack(spacing: 0) {
                Button("Ping").frame(width: 100, height: 20).onTap { emit("ping") }
                Button("Hide").frame(width: 100, height: 20).onTap { shown = false }
                if shown {
                    Button("Gone").frame(width: 100, height: 20).onTap { count += 1 }
                }
            }
        "#);
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 3);
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity = |index: usize| -> i64 {
            rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap()
        };
        let press = |revision, index| {
            let data = written(&[Int(identity(index)), Bool(false), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let ok = press(first, 0);
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        let hid = press(first, 1);
        assert_eq!(hid.state, crate::DONE);
        assert!(crate::free(hid.id));
        let stale = press(first, 2);
        assert_eq!(stale.state, crate::REFUSED);
        assert_eq!(stale.reason, super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 1), "0");
        assert!(crate::free(id));

        let id = hosted(r#"
            state shown = true
            state count = 0
            VStack(spacing: 0) {
                Button("Ping").frame(width: 100, height: 20).onTap { emit("ping") }
                if shown {
                    Button("Gone").frame(width: 100, height: 20).onTap { count += 1 }
                }
            }
        "#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity = |index: usize| -> i64 {
            rows[index][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap()
        };
        let press = |index| {
            let data = written(&[Int(identity(index)), Bool(false), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, first, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let ok = press(0);
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        requested(id, &[Text("send"), Int(1), List(&[Int(0), Int(0), Bool(false)])]);
        let stale = press(1);
        assert_eq!(stale.state, crate::REFUSED);
        assert_eq!(stale.reason, super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 1), "0");
        assert!(crate::free(id));
    }

    #[test]
    fn spoken_actions_stop_when_a_command_is_no_longer_offered() {
        use Input::{Bool, Int, Null, Text};
        let id = hosted(r#"
            state count = 0
            Slider(value: $count, min: 0, max: 5, step: 1).disabled(count > 0).accessibilityLabel("Level")
        "#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let adjust = || {
            let data = written(&[Int(identity), Bool(false), Int(2), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, first, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let ok = adjust();
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        let stale = adjust();
        assert_eq!(stale.state, crate::REFUSED);
        assert_eq!(stale.reason, super::super::Reason::Stale as u32);
        assert_eq!(slot(id, 0), "1");
        assert!(crate::free(id));

        let id = hosted(r#"
            state names = ["Read", "Delete"]
            Text("Message").accessibilityAction(names) { emit("message", names[action]); names = ["Delete"] }
        "#);
        let rows = told(id, false).unwrap();
        let first = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let identity: i64 = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let named = || {
            let data = written(&[Int(identity), Bool(false), Int(7), Int(0), Input::List(&[Text("Read")]), Int(0), Int(0), Int(200), Int(100), Int(0)]);
            accessibility_action(id, first, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()))
        };
        let ok = named();
        assert_eq!(ok.state, crate::DONE);
        assert!(crate::free(ok.id));
        let stale = named();
        assert_eq!(stale.state, crate::REFUSED);
        assert_eq!(stale.reason, super::super::Reason::Stale as u32);
        assert!(crate::free(id));
    }

    #[test]
    fn paste_target_follows_the_live_text_or_search_field() {
        use Input::{Int, List, Text};
        use super::super::queries::query;
        install_field_host();
        for (source, expected) in [
            (r#"VStack { TextField("Task") }.id("task.1")"#, Some(("task.1", false))),
            (r#"SearchField("Find").id("search")"#, Some(("search", false))),
            (r#"TextField("Name").secretField("name").id("secret")"#, Some(("secret", true))),
            (r#"TextField("Word").secure().id("word")"#, Some(("word", true))),
            (r#"TextField("No name")"#, None),
            (r#"state pin = ""
                CodeField(count: 4, code: $pin).id("pin")"#, None),
        ] {
            let id = open(source);
            asked(id, &[Int(16), Int(0)]);
            let data = query(id, &[Text("editing")]).unwrap();
            let [lease, field] = [0, 12].map(|start| i64::from_le_bytes(data[start..start + 8].try_into().unwrap()));
            let target = |lease| query(id, &[Text("editing"), List(&[Int(id as i64), Int(field), Int(lease)]), Text("paste")]);
            assert_eq!(target(lease - 1), None);
            let bytes = target(lease).unwrap();
            if let Some((name, secret)) = expected {
                let mut rest = bytes.as_slice();
                assert_eq!(text(&mut rest), name, "{source}");
                assert_eq!(rest, [u8::from(secret)], "{source}");
            } else {
                assert!(bytes.is_empty(), "{source}");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn only_a_plain_field_offers_the_writing_commands() {
        use Input::{Int, List, Text};
        use super::super::queries::query;
        install_field_host();
        let writing = ["pasteAsPlainText:", "checkSpelling:", "showGuessPanel:", "uppercaseWord:", "lowercaseWord:", "capitalizeWord:", "startSpeaking:",
            "lookUpInDictionary:", "orderFrontSubstitutionsPanel:", "replaceTextInSelection:", "toggleContinuousSpellChecking:", "ignoreSpelling:",
            "stopSpeaking:", "learnSpelling:", "changeSpelling:", "applySpellingGuess:"];
        for (field, plain) in [
            (r#"TextField(text: $word)"#, true),
            (r#"TextField(text: $word).secure()"#, false),
            (r#"TextField("Word").secretField("secret")"#, false),
            (r#"TextField(text: $word).contentType("password")"#, false),
            (r#"CodeField(count: 4, code: $word)"#, false),
        ] {
            let id = open(&format!("state word = \"1234\"\nVStack {{ {field} }}"));
            let [lease, owner] = focused_field(id);
            let field_id = [Int(id as i64), Int(owner), Int(lease)];
            for command in writing {
                let answer = query(id, &[Text("editing"), List(&field_id), Text(command)]);
                assert_eq!(answer == Some(vec![1]), plain, "{field} {command}");
            }
            for command in ["toggleGrammarChecking:", "toggleSmartInsertDelete:", "toggleAutomaticLinkDetection:", "toggleAutomaticDataDetection:", "toggleBoldface:"] {
                assert_ne!(query(id, &[Text("editing"), List(&field_id), Text(command)]), Some(vec![1]), "{field} {command}");
            }
            let menu = String::from_utf8_lossy(&query(id, &[Text("selectionMenu")]).unwrap_or_default()).into_owned();
            for command in ["pasteAsPlainText:", "lookUpInDictionary:", "showGuessPanel:", "uppercaseWord:", "startSpeaking:"] {
                assert_eq!(menu.contains(command), plain, "{field} {command} {menu}");
            }
            assert!(crate::free(id));
        }
    }

    fn focused_field(id: u64) -> [i64; 2] {
        use Input::{Int, Text};
        super::super::find::<super::super::PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().display_link = true;
        asked(id, &[Int(16), Int(0)]);
        asked(id, &[Int(13), Text("5")]);
        let data = super::super::queries::query(id, &[Text("editing")]).unwrap();
        [0, 12].map(|start| i64::from_le_bytes(data[start..start + 8].try_into().unwrap()))
    }

    #[test]
    fn a_key_entry_keeps_its_answers_to_commands() {
        use Input::{Int, List, Text};
        use super::super::queries::query;
        install_field_host();
        let id = open(r#"VStack { KeyEntry(text: "12", selection: [0, 0]) }"#);
        let [lease, owner] = focused_field(id);
        let field_id = [Int(id as i64), Int(owner), Int(lease)];
        for (command, allowed) in [("startSpeaking:", 1), ("checkSpelling:", 1), ("pasteAsPlainText:", 1), ("toggleBoldface:", 1), ("copy:", 0)] {
            assert_eq!(query(id, &[Text("editing"), List(&field_id), Text(command)]), Some(vec![allowed]), "{command}");
        }
        assert!(crate::free(id));
    }

    #[test]
    fn the_word_commands_change_the_case_of_the_word_or_the_selection() {
        use Input::{Int, Text};
        install_field_host();
        for (secure, expected) in [("", ["one TWO three", "one two three", "one Two three", "One Two Three"]), (".secure()", ["one two three"; 4])] {
            let id = open(&format!("state word = \"one two three\"\nTextField(text: $word){secure}"));
            asked(id, &[Int(16), Int(0)]);
            asked(id, &[Int(18), Int(5), Int(5)]);
            let read = || crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap();
            for (command, word) in ["uppercaseWord:", "lowercaseWord:", "capitalizeWord:"].into_iter().zip(expected) {
                asked(id, &[Int(11), Text(""), Text(command), Int(0)]);
                assert_eq!(read(), word, "{secure} {command}");
            }
            asked(id, &[Int(18), Int(0), Int(13)]);
            asked(id, &[Int(11), Text(""), Text("capitalizeWord:"), Int(0)]);
            assert_eq!(read(), expected[3], "{secure}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_paste_into_a_masked_field_tells_the_document_no_text() {
        use Input::{Int, Text};
        install_field_host();
        for field in [r#"TextField("Word").secure()"#, r#"TextField("Word").secretField("word")"#] {
            let id = open(&format!(r#"state heard = ""
                on paste(id, text) {{ heard = id + "/" + text }}
                VStack {{ {field}.id("word") }}"#));
            asked(id, &[Int(16), Int(0)]);
            asked(id, &[Int(13), Text("hunter2")]);
            let heard = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap();
            assert_eq!(heard, "word/", "{field}");
        }
    }

    #[test]
    fn clearing_a_field_preedit_before_the_commit_keeps_the_selected_emoji() {
        use Input::{Int, Text};
        install_field_host();
        let id = open(r#"state draft = "a😀b"
            TextField(text: $draft).frame(width: 120, height: 28).onChange { emit("change") }"#);
        let changes = |event: &[Input<'_>]| asked(id, event).windows(6).filter(|item| *item == b"change").count();
        let read = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        asked(id, &[Int(16), Int(0)]);
        asked(id, &[Int(18), Int(1), Int(3)]);
        let selected = read();
        for draft in ["ㅎ", "하", "한", ""] {
            let end = Int(draft.encode_utf16().count() as i64);
            assert_eq!(changes(&[Int(14), Text(draft), end, end]), 1, "{draft:?}");
        }
        assert_eq!(read(), selected);
        assert_eq!(changes(&[Int(12), Text("한")]), 1);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "a한b")).unwrap();
        for draft in ["ㄱ", "그", "글", ""] {
            let end = Int(draft.encode_utf16().count() as i64);
            assert_eq!(changes(&[Int(14), Text(draft), end, end]), 1, "{draft:?}");
        }
        assert_eq!(changes(&[Int(12), Text("글")]), 1);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "a한글b")).unwrap();
        let reply = read();
        let undo = reply.len() - 36;
        assert_eq!(&reply[undo..undo + 4], &1u32.to_le_bytes());
        assert!(crate::free(id));
    }

    #[test]
    fn escape_restores_the_text_and_selection_replaced_by_preedit() {
        use Input::{Int, Null, Text};
        install_field_host();
        let id = open(
            r#"state draft = "a😀b"
            TextField(text: $draft).frame(width: 120, height: 28)"#,
        );
        let read = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        asked(id, &[Int(16), Int(0)]);
        asked(id, &[Int(18), Int(3), Int(1)]);
        let selected = read();
        asked(id, &[Int(14), Text("한"), Int(1), Int(1)]);
        assert_ne!(read(), selected);
        asked(id, &[Int(11), Text("escape"), Null, Int(0)]);
        crate::with_page_snapshot(id, |s| {
            assert_eq!(
                s.session.values().text(s.session.state()[0]).unwrap(),
                "a😀b"
            );
        })
        .unwrap();
        assert_eq!(read(), selected);
        assert!(crate::free(id));
    }

    #[test]
    fn edits_belong_to_the_field_and_composition_that_requested_them() {
        use Input::{Bool, Int, List, Text};
        install_field_host();
        let id = open(r#"state draft = "a😀b"
            VStack {
                for i in range(2) key i {
                    TextField("Message", text: $draft).frame(width: 120, height: 28).id("same").onChange { emit("change") }
                }
            }"#);
        let read = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        let handle = || {
            let data = read();
            [0, 12].map(|start| i64::from_le_bytes(data[start..start + 8].try_into().unwrap()))
        };
        let edit = |[lease, field]: [i64; 2], event: &[Input<'_>], width| {
            let surface = [width, 100, 0, 1, 1, 0, 1, 1].map(Int);
            let context = [Int(0), Int(0), Int(0), Bool(true), List(&[Int(id as i64), Int(field), Int(lease)])];
            let packet = written(&[List(&surface), List(&[]), List(&context), List(&[List(event)])]);
            dispatch(id, Some(&[b"LPI1", &packet[..]].concat()))
        };
        let focus = |at| { asked(id, &[Int(16), Int(at)]); };
        focus(0);
        let first = handle();
        let lookup = |what| {
            let handle = [Int(id as i64), Int(first[1]), Int(first[0])];
            super::super::queries::query(id, &[Text("editing"), List(&handle), Text(what)])
        };
        assert_eq!(lookup("owner").unwrap(), first[1].to_le_bytes());
        assert_eq!(lookup("bounds").unwrap()[16..], [120f64, 28.].map(f64::to_le_bytes).concat());
        let sent = edit(first, &[Int(14), Text("中"), Int(1), Int(3), Int(1), Int(1)], 200);
        assert_eq!(sent.state, crate::DONE);
        assert!(crate::free(sent.id));
        for (text, units) in [("にほん", 3), ("한국", 2)] {
            let sent = edit(first, &[Int(14), Text(text), Int(units), Int(units)], 260);
            assert_eq!(sent.state, crate::DONE);
            assert!(crate::free(sent.id));
            let draft = read();
            assert_eq!(&draft[24..24 + text.len() + 2], format!("a{text}b").as_bytes());
            let cursor = 30 + text.len();
            assert_eq!(draft[cursor..cursor + 16], [1 + units as u32, 1 + units as u32, 1, 1 + units as u32].map(u32::to_le_bytes).concat());
        }
        let composition = read();
        for tail in [vec![Int(1)], vec![Int(1), Int(1), Int(1)]] {
            let mut invalid = vec![Int(14), Text("late"), Int(1), Int(3)];
            invalid.extend(tail);
            assert_eq!(edit(first, &invalid, 260).state, crate::REFUSED);
            assert_eq!(read(), composition);
        }
        let locked = find::<PageHandle>(id).unwrap();
        let guard = locked.lock().unwrap();
        assert_eq!(edit(first, &[Int(15)], 200).reason, super::super::Reason::Busy.refused().reason);
        drop(guard);
        assert_eq!(read(), composition);
        let sent = edit(first, &[Int(12), Text("文")], 260);
        assert_eq!(sent.state, crate::DONE);
        let reply = find::<Vec<u8>>(sent.id).unwrap();
        assert_eq!(reply.windows(6).filter(|item| *item == b"change").count(), 1);
        assert_eq!(reply[4] & 4, 0);
        assert!(crate::free(sent.id));
        focus(1);
        assert_ne!(first, handle());
        assert!(lookup("owner").is_none() && lookup("bounds").is_none());
        assert_eq!(edit(first, &[Int(12), Text("stale")], 260).reason, super::super::Reason::Stale.refused().reason);
        focus(0);
        assert_ne!(first, handle());
        assert_ne!(edit(first, &[Int(12), Text("late")], 260).state, crate::DONE);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "a文b")).unwrap();
        assert!(crate::free(id));
    }

    fn return_in_field(id: u64) -> Vec<u8> {
        use Input::{Bool, Int, List, Null, Text};
        let data = super::super::queries::query(id, &[Text("editing")]).unwrap();
        let [lease, field] = [0, 12].map(|start| i64::from_le_bytes(data[start..start + 8].try_into().unwrap()));
        let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Int);
        let context = [Int(0), Int(0), Int(0), Bool(true), List(&[Int(id as i64), Int(field), Int(lease)])];
        let event = [Int(11), Text("enter"), Null, Int(0)];
        let packet = written(&[List(&surface), List(&[]), List(&context), List(&[List(&event)])]);
        let answer = dispatch(id, Some(&[b"LPI1", &packet[..]].concat()));
        assert_eq!(answer.state, crate::DONE);
        let bytes = find::<Vec<u8>>(answer.id).unwrap().to_vec();
        assert!(crate::free(answer.id));
        bytes
    }

    #[test]
    fn return_submits_the_focused_text_once_after_committing_the_ime() {
        use Input::{Int, Text};
        install_field_host();
        let id = hosted(r#"
            state note = "a"
            state sent = ""
            VStack(spacing: 0) {
                TextField("First").frame(height: 40).onTap { sent = "wrong" }
                TextField("Second", text: $note).limit(2).frame(height: 40)
                    .onChange { sent = sent + "(" + note + ")" }
                    .onTap { sent = sent + "[" + note + "]"; emit("submitted") }
            }
        "#);
        let sent = || crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[1]).unwrap().to_string()).unwrap();
        let check = |expected: &str, selection: [usize; 2], marked: [usize; 2]| {
            let response = super::super::queries::query(id, &[Text("editing")]).unwrap();
            let mut rest = &response[20..];
            assert_eq!(text(&mut rest), expected);
            let [secure, anchor, caret, from, to] = [(); 5].map(|_| count(&mut rest));
            assert_eq!((secure, [anchor, caret], [from, to]), (0, selection, marked));
        };
        let enter = || {
            let reply = return_in_field(id);
            assert_eq!(reply[4], 1, "no second slot write, submit report or window return");
            let mut rest = &reply[5 + 4 + 8..];
            for _ in 0..count(&mut rest) { let _slot = count(&mut rest); }
            assert_eq!(count(&mut rest), 1);
            assert_eq!(rest.split_off_first(), Some(&131), "direct emit");
            assert_eq!(text(&mut rest), "submitted");
            assert_eq!(count(&mut rest), 0);
            assert_eq!(count(&mut rest), 5);
            assert!(rest.is_empty());
        };
        let none = [u32::MAX as usize; 2];
        type_field(id, Typed::Focus(Some(1), None));
        type_field(id, Typed::Select([1, 1]));
        let mark = type_field(id, Typed::Marked { text: "界!", start: 2, end: 2 });
        assert_eq!(mark & (4 | 16 | 32), 0);
        check("a界!", [3, 3], [1, 3]);
        assert_eq!(sent(), "");
        enter();
        check("a界", [2, 2], none);
        assert_eq!(sent(), "(a界)[a界]");
        type_field(id, Typed::Select([2, 1]));
        enter();
        check("a界", [2, 1], none);
        assert_eq!(sent(), "(a界)[a界][a界]");

        let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Int);
        let updates = [Input::List(&[Int(0), Int(0), Text("")])];
        let packet = [Input::List(&surface), Input::List(&[]), Input::List(&updates), Input::List(&[])];
        let bytes = [b"LPI1", &written(&packet)[..]].concat();
        assert_eq!(crate::page::step(id, Some(&bytes), Output::Advance).state, crate::DONE);
        check("", [0, 0], none);
        type_field(id, Typed::Text("b"));
        check("b", [1, 1], none);
        assert_eq!(sent(), "(a界)[a界][a界](b)");
        assert!(crate::free(id));
    }

    #[test]
    fn a_rewritten_binding_reports_the_next_insertion_point_before_the_next_key() {
        use Input::Int;
        install_field_host();
        let id = hosted(r#"
            state note = " ab12cd "
            TextField("Hex", text: $note).frame(height: 40).onTap { note = "AB12CD" }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Select([3, 3]));
        assert_eq!(return_in_field(id)[4], 1);
        let check = |expected: &str, caret| {
            let response = asked(id, &[Int(17)]);
            let mut rest = &response[12..];
            assert_eq!(text(&mut rest), expected);
            assert_eq!([(); 3].map(|_| count(&mut rest)), [0, caret, caret]);
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.layout.active_field(0).unwrap().edit.caret(), caret);
            }).unwrap();
        };
        check("AB12CD", 2);
        type_field(id, Typed::Text("f"));
        check("ABf12CD", 3);
        assert!(crate::free(id));
    }

    #[test]
    fn return_submits_the_original_field_when_the_commit_removes_it() {
        use Input::Text;
        install_field_host();
        let id = hosted(r#"
            state note = ""
            state sent = ""
            VStack(spacing: 0) {
                if note == "" {
                    TextField("First", text: $note).limit(1).frame(height: 40).onTap { sent = note }
                }
                TextField("Next").frame(height: 40).onTap { sent = "wrong" }
            }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Marked { text: "猫x", start: 2, end: 2 });
        assert_eq!(return_in_field(id)[4] & (16 | 32), 0);
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[1]).unwrap(), "猫");
        }).unwrap();
        assert!(super::super::queries::query(id, &[Text("editing")]).unwrap().is_empty());
        assert!(crate::free(id));
    }

    #[test]
    fn a_busy_host_blocks_only_the_submission_and_not_the_edit() {
        use Input::{Int, Null, Text};
        install_field_host();
        let host_busy = 1 << 31;
        let id = hosted(r#"
            state note = ""
            state sent = ""
            TextField("Note", text: $note).lineLimit(4).frame(height: 80)
                .onTap { sent = sent + "[" + note + "]" }
        "#);
        let state = |index: usize| crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[index]).unwrap().to_string()).unwrap();
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Marked { text: "界", start: 1, end: 1 });
        let press = |flags| asked(id, &[Int(11), Text("enter"), Null, Int(flags)])[4];
        assert_eq!(press(host_busy) & (1 | 16 | 32), 1);
        assert_eq!(state(0), "界");
        assert_eq!(state(1), "");
        assert_eq!(press(host_busy | 1 << 17) & (1 | 16 | 32), 1);
        assert_eq!(state(0), "界\n");
        assert_eq!(state(1), "");
        assert_eq!(press(0) & (1 | 16 | 32), 1);
        assert_eq!(state(1), "[界\n]");
        assert!(crate::free(id));
        let id = hosted(r#"TextField("Plain").frame(height: 80)"#);
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(asked(id, &[Int(11), Text("enter"), Null, Int(host_busy)])[4], 1 | 16);
        assert!(crate::free(id));
    }

    #[test]
    fn a_newline_and_a_busy_field_do_not_report_a_submit() {
        use Input::{Int, Null};
        install_field_host();
        for (options, flags, expected) in [
            (".lineLimit(4)", 1 << 17, ""),
            (".lineLimit(4)", 1 << 19, ""),
            (".lineLimit(4)", 0, "note"),
            (".lineLimit(4)", (1 << 20) | (1 << 17), "note"),
            (".busy(true)", 0, ""),
            (".secure(true)", 0, "note"),
            (".secure(true).busy(true)", 0, ""),
        ] {
            let source = format!(r#"
                state note = "note"
                state sent = ""
                TextField("Input", text: $note).frame(height: 80){options}.onTap {{ sent = note }}
            "#);
            let id = hosted(&source);
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Select([4, 4]));
            let press = asked(id, &[Int(11), Int(36), Null, Int(flags)]);
            assert_eq!(press[4] & (16 | 32), 0, "{options}");
            if options == ".secure(true)" {
                let reply = return_in_field(id);
                assert_eq!(reply[4] & (4 | 16 | 32 | 128), 0);
                assert!(!reply.windows(4).any(|s| s == b"note"));
            }
            crate::with_page_snapshot(id, |s| {
                let note = s.session.values().text(s.session.state()[0]).unwrap();
                assert_eq!(note, if flags != 0 && expected.is_empty() { "note\n" } else { "note" }, "{options}");
                assert_eq!(s.session.values().text(s.session.state()[1]).unwrap(), expected, "{options}");
            }).unwrap();
            assert!(crate::free(id));
        }
        for (options, returned) in [("", 16), (".lineLimit(4)", 0)] {
            let id = hosted(&format!(r#"TextField("Plain").frame(height: 80){options}"#));
            type_field(id, Typed::Focus(Some(0), None));
            assert_eq!(return_in_field(id)[4], 1 | returned, "{options}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn return_in_a_password_field_runs_its_action_with_the_text_as_in_swift() {
        use Input::{Int, Null, Text};
        install_field_host();
        for (field, told, answer) in [
            (r#"TextField("Password", text: $word).secure()"#, "[hunter]", 1),
            (r#"TextField("Password").secure().secretField("word")"#, "", 1 | 16),
            (r#"TextField("Note").secretField("word").lineLimit(4)"#, "", 1 | 16),
        ] {
            let id = hosted(&format!(r#"
                state word = "hunte"
                state told = ""
                {field}.frame(height: 40).onTap {{ told = told + "[" + word + "]" }}
            "#));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Select([5, 5]));
            type_field(id, Typed::Text("r"));
            assert_eq!(asked(id, &[Int(11), Text("enter"), Null, Int(0)])[4] & (1 | 16 | 32), answer, "{field}");
            crate::with_page_snapshot(id, |s| {
                assert_eq!(s.session.values().text(s.session.state()[1]).unwrap(), told, "{field}");
            }).unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn hosted_edits_return_the_slot_change_without_the_secret() {
        use Input::{Bool, Int, List, Text};
        install_field_host();
        let id = open(r#"state pin = ""
            TextField("PIN", text: $pin).secure()"#);
        asked(id, &[Int(16), Int(0)]);
        let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Int);
        let send = written(&[List(&surface), List(&[]), List(&[Int(0), Int(0), Int(0), Bool(true)]), List(&[List(&[Int(12), Text("918273")])])]);
        let answer = dispatch(id, Some(&[b"LPI1", &send[..]].concat()));
        assert_eq!(answer.state, crate::DONE);
        let edit = find::<Vec<u8>>(answer.id).unwrap();
        let read = super::super::queries::query(id, &[Text("editing")]).unwrap();
        assert!(!read.is_empty());
        for data in [edit.as_slice(), read.as_slice()] {
            assert!(!data.windows(6).any(|part| part == b"918273"));
        }
        assert_eq!(edit[4], 1);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "918273")).unwrap();
        assert!(crate::free(answer.id));
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_limits_a_word_replaced_by_an_input_method() {
        let id = open(r#"state digits = "48"
            TextField("Digits", text: $digits).allow("[0-9]").limit(3)"#);
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(type_field(id, Typed::Replace { range: [0, 2], text: "a1b234", marked: None }), 1);
        type_field(id, Typed::Replace { range: [0, 2], text: "1234", marked: None });
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.active_field(0).unwrap().edit.text(), "123");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_follows_security_changes_before_the_next_key() {
        install_field_host();
        let id = open(r#"state pin = ""
            TextField("Password", text: $pin).secure(pin != "")"#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("x"));
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            assert!(field(live, &[]).unwrap()[12..20] == [0, 0, 0, 0, 1, 0, 0, 0]);
            assert!(live.page.typing().unwrap().synced.text.is_empty());
            assert!(live.page.field_edit().unwrap().text() == "•");
        }
        type_field(id, Typed::Key { code: 51, letter: None, flags: 0 });
        {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            assert_eq!(field(live, &[]).unwrap()[12..20], [0; 8]);
        }
        assert!(crate::free(id));
    }

    fn update_first_slot(id: u64, value: Input<'_>) {
        write_state(id, 0, value);
    }

    fn write_state(id: u64, slot: u32, value: Input<'_>) {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let event = loom_runtime::session::Event::Set(loom_runtime::model::SlotId(slot), value);
        perform(live, live.surface, &[event], &[], Output::Advance).unwrap();
    }

    #[test]
    fn hosted_field_cannot_undo_a_password_deletion_after_revealing_the_field() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        let id = open(r#"state hidden = true
            state pin = ""
            TextField("Password", text: $pin).secure(hidden)"#);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("abc"));
        type_field(id, Typed::Select([0, 3]));
        type_field(id, Typed::Key { code: 51, letter: None, flags: 0 });
        update_first_slot(id, Input::Bool(false));
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            assert!(field(live, &[]).unwrap()[12..20] == [0; 8]);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_types_after_the_dots_of_an_external_password() {
        let id = open(r#"state pin = ""
            TextField("Password", text: $pin).secure(pin != "")"#);
        type_field(id, Typed::Focus(Some(0), None));
        update_first_slot(id, Input::Text("a😀"));
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.active_field(0).unwrap().edit.selection(), 2..2);
        }).unwrap();
        type_field(id, Typed::Text("x"));
        crate::with_page_snapshot(id, |s| {
            assert!(s.session.values().text(s.session.state()[0]).unwrap() == "a😀x");
        }).unwrap();
        assert!(crate::free(id));
    }

    fn password() -> u64 {
        install_field_host();
        let id = open(r#"state pin = ""
            TextField("Password", text: $pin).secure()"#);
        assert_eq!(type_field(id, Typed::Focus(Some(0), None)), 1);
        assert_eq!(type_field(id, Typed::Text("e\u{301}👩‍👧z")), 5);
        id
    }

    #[test]
    fn hosted_field_keeps_passwords_out_of_composition_and_window_text() {
        let id = password();
        type_field(id, Typed::Replace { range: [0, 1], text: "x", marked: Some([0, 1]) });
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let typing = live.page.typing().unwrap();
            assert!(typing.editor.edit.marked().is_none() && !typing.editor.edit.multiline);
            assert!(typing.synced.text.is_empty());
            assert!(live.page.field_edit().unwrap().text() == "•••");
            let reply = field(live, &[]).unwrap();
            assert!(reply[12..20] == [0, 0, 0, 0, 1, 0, 0, 0]);
            assert!(reply[20..28] == [3, 0, 0, 0, 3, 0, 0, 0]);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_edits_passwords_by_the_positions_of_the_dots() {
        let id = password();
        let selection = || crate::with_page_snapshot(id, |s| {
            let edit = &s.layout.active_field(0).unwrap().edit;
            (edit.anchor(), edit.caret())
        }).unwrap();
        type_field(id, Typed::Select([2, 1]));
        assert_eq!(selection(), (2, 1));
        type_field(id, Typed::Caret { offset: 1, clicks: 1 });
        assert_eq!(selection(), (1, 1));
        type_field(id, Typed::Reach(2));
        assert_eq!(selection(), (1, 2));
        type_field(id, Typed::Replace { range: [1, 2], text: "a", marked: None });
        assert_eq!(selection(), (2, 2));
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let typing = guard.as_mut().unwrap().page.typing().unwrap();
            let expected = "e\u{301}az";
            assert!(typing.editor.edit.text() == expected);
            assert!(typing.synced.text.is_empty());
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_field_drag_and_selection_paste_do_not_export_passwords() {
        use loom_runtime::controls::keyboard::COMMAND;
        let id = password();
        let press = Press { point: Point { x: 10., y: 20. }, clicks: 1, extends: false };
        type_field(id, Typed::Focus(Some(0), Some(press)));
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            select_to(live, Point { x: 130., y: 20. }, live.surface).unwrap();
            let edit = live.page.field_edit().unwrap();
            assert!(edit.selection() == (1..3) && edit.selected() == "••");
            let reply = field(live, &[]).unwrap();
            assert!(reply[12..20] == [0, 0, 0, 0, 1, 0, 0, 0]);
        }
        for (code, letter) in [(8, "c"), (7, "x")] {
            assert_eq!(type_field(id, Typed::Key { code, letter: Some(letter), flags: COMMAND }), 1);
        }
        assert_eq!(type_field(id, Typed::Paste("v")), 5);
        crate::with_page_snapshot(id, |s| {
            assert!(s.layout.active_field(0).unwrap().edit.text() == "••");
        }).unwrap();
        assert!(crate::free(id));
    }

    fn told_of_field(id: u64) -> Vec<u8> {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        field(guard.as_mut().unwrap(), &[]).unwrap()[12..].to_vec()
    }

    fn held_text(id: u64) -> String {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        guard.as_mut().unwrap().page.typing().unwrap().editor.edit.text().to_owned()
    }

    #[test]
    fn a_private_field_shown_in_clear_gives_its_text_to_no_other_program() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        for shown in ["", ".secure(false)"] {
            let id = open(&format!("TextField(\"Word\"){shown}.secretField(\"word\")"));
            let command = |code, letter| type_field(id, Typed::Key { code, letter: Some(letter), flags: COMMAND });
            assert_eq!(type_field(id, Typed::Focus(Some(0), None)), 1);
            assert_eq!(type_field(id, Typed::Text("river")), 1);
            assert_eq!(told_of_field(id)[..16], [0, 0, 0, 0, 1, 0, 0, 0, 5, 0, 0, 0, 5, 0, 0, 0], "{shown}");
            assert_eq!([command(0, "a"), command(8, "c"), command(7, "x")], [1; 3], "{shown}");
            assert_eq!(told_of_field(id)[..16], [0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 5, 0, 0, 0], "{shown}");
            type_field(id, Typed::Marked { text: "sea", start: 3, end: 3 });
            type_field(id, Typed::Replace { range: [0, 5], text: "sea", marked: Some([3, 3]) });
            assert_eq!((held_text(id).as_str(), &told_of_field(id)[16..24]), ("river", &[255; 8][..]), "{shown}");
            assert_eq!((type_field(id, Typed::Text("bed")), held_text(id).as_str()), (1, "bed"), "{shown}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_field_that_turns_private_while_it_is_typed_in_stops_giving_its_text() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        let id = open(r#"state name = ""
            TextField("Word").secretField(name)"#);
        let copy = || type_field(id, Typed::Key { code: 8, letter: Some("c"), flags: COMMAND });
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("river"));
        type_field(id, Typed::Select([0, 5]));
        assert_eq!((copy(), &told_of_field(id)[..13]), (3, &b"\x05\0\0\0river\0\0\0\0"[..]));
        update_first_slot(id, Input::Text("word"));
        assert_eq!((told_of_field(id)[..8].to_vec(), copy(), held_text(id).as_str()), (vec![0, 0, 0, 0, 1, 0, 0, 0], 1, "river"));
        assert!(crate::free(id));
    }

    #[test]
    fn a_secret_field_is_found_by_its_name_and_never_tells_what_is_typed_in_it() {
        use loom_runtime::{access::Role, model::Frame};
        install_field_host();
        let holds = |bytes: &[u8], text: &str| bytes.windows(text.len()).any(|at| at == text.as_bytes());
        let words = ["zorbel", "quintavomir"];
        let digits = ["13579", "86420"];
        let password = r#"TextField("Password").secretField("pin")"#;
        let fields = [
            (password.to_owned(), Role::TextField, "Password", words),
            (format!("{password}.secure()"), Role::TextField, "Password", words),
            (format!("{password}.secure(false)"), Role::TextField, "Password", words),
            (format!(r#"{password}.rich(["plainGrowing": true])"#), Role::TextField, "Password", words),
            (r#"CodeField(count: 8).secretField("pin").accessibilityLabel("Passcode")"#.to_owned(), Role::Group, "Passcode", digits),
        ];
        let area = Frame { x: 0., y: 0., width: 200., height: 100. };
        let bounds = crate::scroll::ControlRect { width: 200., height: 100., ..Default::default() };
        let surface = crate::page::SpokenSurface { bounds, slide: u32::MAX, shown: 0. };
        let mut leaks = Vec::new();
        for (field, role, name, typed) in &fields {
            for (sensitive, focused) in [(false, false), (false, true), (true, false), (true, true)] {
                let case = format!("{field} sensitive={sensitive} focused={focused}");
                let answers = typed.map(|typed| {
                    let id = open(field);
                    type_field(id, Typed::Focus(Some(0), None));
                    type_field(id, Typed::Text(typed));
                    if !focused {
                        type_field(id, Typed::Focus(None, None));
                    }
                    let kept = crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text("pin")]).unwrap();
                    assert!(kept == [&(typed.len() as u32).to_le_bytes()[..], typed.as_bytes()].concat(), "{case}");
                    let spoken = crate::page::spoken_tree(id, sensitive, surface, f64::NAN, f64::NAN, u64::MAX);
                    let told = crate::page::told(id, sensitive, area);
                    let answers = [("spoken", spoken), ("told", told)].map(|(path, answer)| {
                        assert_eq!(answer.state, crate::DONE, "{case} {path}");
                        let bytes = crate::find::<Vec<u8>>(answer.id).unwrap().to_vec();
                        assert!(crate::free(answer.id));
                        if holds(&bytes, typed) {
                            leaks.push(format!("{case} {path}: tells the text"));
                        }
                        (path, bytes)
                    });
                    let handle = find::<PageHandle>(id).unwrap();
                    {
                        let mut guard = handle.lock().unwrap();
                        let live = guard.as_mut().unwrap();
                        let host = crate::page::Spoken(sensitive, None, None, None, false);
                        let spoken_rows = live.page.spoken_nodes(&host).unwrap();
                        let (told_rows, _) = live.page.told_nodes(&host, area, &mut live.metrics, None).unwrap().unwrap();
                        for (path, rows) in [("spoken rows", &spoken_rows), ("told rows", &told_rows)] {
                            if rows.iter().any(|row| [row.value.as_deref().unwrap_or_default(), &row.label, &row.help].iter().any(|text| text.contains(typed))) {
                                leaks.push(format!("{case} {path}: hold the text"));
                            }
                        }
                        if sensitive {
                            assert!(spoken_rows.iter().any(|row| row.role == *role && row.label == *name), "{case}");
                            assert!(answers.iter().all(|(_, bytes)| holds(bytes, name)), "{case}");
                        }
                    }
                    assert!(crate::free(id));
                    answers
                });
                for ((path, short), (_, long)) in answers[0].iter().zip(&answers[1]) {
                    if short != long {
                        leaks.push(format!("{case} {path}: changes with the text"));
                    }
                }
            }
        }
        assert!(leaks.is_empty(), "{leaks:#?}");
    }

    #[test]
    fn a_private_field_tells_its_document_the_length_and_a_masked_one_the_text() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        let told = |field: &str| {
            let id = open(&format!("state told = \"\"\n{field}"));
            type_field(id, Typed::Focus(Some(0), None));
            let inputs = [
                Typed::Text("river"),
                Typed::Text("🔑"),
                Typed::Key { code: 51, letter: None, flags: 0 },
                Typed::Key { code: 0, letter: Some("a"), flags: COMMAND },
                Typed::Text("x"),
                Typed::Paste("sea"),
            ];
            let told = inputs.map(|input| {
                type_field(id, input);
                crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_string()).unwrap()
            });
            assert!(crate::free(id));
            told
        };
        let private = r#".secretField("word").onChange { told = "\(newValue.kind) \(newValue.length)" }"#;
        for shown in ["", ".secure(false)", ".secure()"] {
            assert_eq!(told(&format!("TextField(\"Word\"){shown}{private}")), ["type 5", "type 7", "delete 5", "delete 5", "delete 1", "type 4"], "{shown}");
        }
        assert_eq!(told(r#"TextField("Word").secure().onChange { told = newValue }"#), ["river", "river🔑", "river", "river", "x", "xsea"]);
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
            let rows = told(id, false).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0][11], format!("{:?}", Input::List(&[Input::Double(percent), Input::Double(0.), Input::Double(100.)])));
            assert_eq!(rows[0][16..], ["44", "Bool(true)"]);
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
    fn told_controls_keep_their_fields_and_their_neighbor() {
        let id = hosted(r#"VStack(spacing: 0) {
            TimePicker(time: ["hours": 9, "minutes": 5, "seconds": 7]).accessibilityLabel("Alarm").frame(width: 120, height: 30)
            CodeField(count: 3).accessibilityLabel("Entry").frame(width: 180, height: 36)
            Text("Next")
        }"#);
        let rows = told(id, false).unwrap();
        assert!(crate::free(id));
        let labels = ["Alarm", "Hours", "Minutes", "Seconds", "Entry", "Digit 1 of 3", "Digit 2 of 3", "Digit 3 of 3", "Next"];
        assert_eq!(rows.len(), labels.len());
        for (index, (row, label)) in rows.iter().zip(labels).enumerate() {
            assert_eq!(row[12], format!("{:?}", Input::Text(label)));
            if index < 8 {
                assert_eq!(row[0], rows[index / 4 * 4][0]);
                assert_eq!(row[1], format!("{:?}", Input::Int((index % 4) as i64)));
            }
        }
        for (row, value) in rows.iter().zip(["09:05:07", "9", "5", "7"]) {
            assert_eq!(row[13], format!("{:?}", Input::Text(value)));
        }
    }

    #[test]
    fn equivalent_control_labels_get_their_headings_and_keep_their_spelling() {
        for (second, first_label, second_label) in [
            ("Cafe\u{301}", "First, Café", "Second, Cafe\u{301}"),
            ("Café", "First, Café", "Second, Café"),
            ("Cafe", "Café", "Cafe"),
        ] {
            let id = hosted(&format!(r#"VStack(spacing: 0) {{
                Text("First")
                Toggle(true).accessibility("Café")
                Text("Second")
                Toggle(true).accessibility("{second}")
            }}"#));
            let rows = told(id, false).unwrap();
            let spoken = {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                live.page.spoken_nodes(&live.metrics).unwrap()
            };
            assert!(crate::free(id));
            for (index, label) in [(1, first_label), (3, second_label)] {
                assert_eq!(rows[index][12], format!("{:?}", Input::Text(label)));
                assert_eq!(spoken[index].label, label);
            }
        }
    }

    #[test]
    fn spoken_markdown_uses_the_rendered_text_to_skip_blank_rows() {
        let id = hosted(
            r#"VStack {
                Text("Top **story**").markdown()
                Text("   ").markdown().accessibilityLabel("Blank")
                Text("Next **post**").markdown().accessibilityLabel("Preview")
                Text(" ").markdown().accessibilityRole("staticText").accessibilityLabel("Named")
            }"#,
        );
        let rows = told(id, false).unwrap();
        assert!(crate::free(id));
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0][12], format!("{:?}", Input::Text("Top story")));
        assert_eq!(rows[1][12], format!("{:?}", Input::Text("Preview")));
        assert_eq!(rows[2][12], format!("{:?}", Input::Text("Named")));
    }

    #[test]
    fn links_inside_texts_are_told_with_the_page_and_the_pressed_one_is_followed() {
        use Input::{Bool, Double, Int, Null, Text};

        let id = crate::page::host::tests::hosted_document(&test_document(r#"
            state opened = ""
            ZStack(alignment: .topLeading) {
                VStack(spacing: 0) {
                    Text("Before")
                    Text("[One](first) or [two](second)").markdown().onLink { opened = "text \(url)" }
                    Text(spans: [["text": "One or two", "host": "message", "gen": 1]]).onLink { opened = "message \(url)" }
                    Text("[One](closed) or [two](locked)").markdown()
                    Text("After")
                }
            }.fillWidth().fillHeight()"#), 16);
        let rows = told(id, false).unwrap();
        let spoken: Vec<_> = rows.iter().map(|row| [1, 2, 7, 8, 12].map(|at| row[at].as_str())).collect();
        let text = |y, label| ["Int(0)", "Int(4)", "0", y, label];
        let link = |part, x, y, label| [part, "Int(5)", x, y, label];
        let [one, two] = [r#"Text("One")"#, r#"Text("two")"#];
        let both = |y| vec![text(y, r#"Text("One or two")"#), link("Int(1)", "0", y, one), link("Int(2)", "24", y, two)];
        assert_eq!(spoken, [vec![text("0", r#"Text("Before")"#)], both("16"), both("32"), both("48"), vec![text("64", r#"Text("After")"#)]].concat());

        let press = |row: &[String]| {
            let number = |at: usize| row[at].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse::<i64>().unwrap();
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let data = written(&[Int(number(0)), Bool(false), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Double(1.)]);
            let answer = accessibility_action(id, revision, number(1) as u32, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            assert!(crate::free(answer.id));
            let opened = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap();
            (opened, [&b"closed"[..], b"locked"].into_iter().find(|target| bytes.ends_with(target)))
        };
        let pressed: Vec<_> = rows.iter().filter(|row| row[2] == "Int(5)").map(|row| press(row)).collect();
        let answered = |target: &str| (target.to_owned(), None);
        assert_eq!(pressed[..4], ["text first", "text second", "message first", "message second"].map(answered));
        assert_eq!(pressed[4..], [&b"closed"[..], b"locked"].map(|target| ("message second".to_owned(), Some(target))));
        let identity = rows[1][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let data = written(&[Int(identity), Bool(false), Int(0)]);
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let native = |part| accessibility_action(id, revision, part, 16, Some(&[b"LPI1", data.as_slice()].concat()));
        assert_eq!(native(3).state, crate::REFUSED);
        let answer = native(2);
        assert_eq!(answer.state, crate::DONE);
        assert!(crate::free(answer.id));
        assert_eq!(native(1).state, crate::REFUSED);
        assert_eq!(crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap(), "text second");
        let identity = rows[4][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
        let data = written(&[Int(identity), Bool(false), Int(0)]);
        for (part, target) in [(1, "message first"), (2, "message second")] {
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let answer = accessibility_action(id, revision, part, 16, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE, "{target}");
            assert!(crate::free(answer.id));
            assert_eq!(crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_owned()).unwrap(), target);
        }
        assert!(crate::free(id));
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
    fn what_a_reader_opens_or_presses_gets_the_middle_of_its_view() {
        use Input::{Bool, Double, Int, Null, Text};
        let id = hosted(r#"
            state at = []
            VStack(spacing: 0, alignment: .leading) {
                VStack(spacing: 0) {
                    Text("Song").frame(height: 20)
                    Segments(titles: ["A", "B"], selected: 0).frame(width: 180, height: 20)
                }.frame(width: 200, height: 40).onMenu { at = [segment, x, y, rootX, rootY] }
                Segments(titles: ["C", "D"], selected: 0).frame(width: 200, height: 20).onMenu { at = [segment, x, y, rootX, rootY] }
                Rect().frame(width: 200, height: 20).accessibility("Photo", role: "button").onTap { at = [x, y, rootX, rootY] }
                Text(join(at, " "))
                Spacer()
            }.fillWidth()
        "#);
        for (label, action, expected) in [
            ("Song", 1, "-1 100 20 100 20"),
            ("B", 1, "1 143.5 30 143.5 30"),
            ("C", 1, "0 51.5 10 51.5 50"),
            ("Photo", 0, "100 10 100 70"),
        ] {
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            let before = told(id, false).unwrap();
            let row = before.iter().find(|row| row[12] == format!("{:?}", Text(label))).unwrap();
            let number = |cell: &String| cell[4..cell.len() - 1].parse::<i64>().unwrap();
            let data = written(&[Int(number(&row[0])), Bool(false), Int(action), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Double(0.)]);
            let answer = accessibility_action(id, revision, number(&row[1]) as u32, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE, "{label}");
            assert!(crate::free(answer.id));
            assert_eq!(told(id, false).unwrap().last().unwrap()[12], format!("{:?}", Text(expected)), "{label}");
        }
        assert!(crate::free(id));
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
    fn hidden_and_sensitive_roles_control_which_toggles_are_read() {
        let shown = [("Toggle(true).accessibility(role: \"sensitive\")", 0, 1), ("Toggle(true)", 1, 1), ("Toggle(true).accessibility(role: \"none\")", 0, 0)];
        for (source, plain, sensitive) in shown {
            let id = open(source);
            assert_eq!([false, true].map(|reads| told(id, reads).unwrap().len()), [plain, sensitive], "{source}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_text_handler_without_action_ranges_leaves_the_label_readable() {
        for (source, scrolls) in [
            (r#"Text("Action").onTextAction { }.fillWidth().fillHeight()"#, false),
            (r#"ScrollView { Text("Action").onTextAction { }.frame(height: 1000) }.fillWidth().fillHeight()"#, true),
        ] {
            let id = hosted(source);
            let rows = told(id, false).unwrap();
            assert!(crate::free(id));
            assert_eq!(rows.len(), if scrolls { 2 } else { 1 }, "{source}");
            if scrolls {
                assert_eq!(rows[0][1..3], ["Int(4294967295)", "Int(20)"]);
            }
            let label = rows.last().unwrap();
            assert_eq!(label[1..3], ["Int(0)", "Int(4)"], "{source}");
            assert_eq!(label[3], format!("Int({})", loom_runtime::access::Allowed::REVEAL.0), "{source}");
            assert_eq!(label[12], r#"Text("Action")"#, "{source}");
        }
    }

    #[test]
    fn hosted_fields_tell_their_name_with_and_without_a_scroll_bar() {
        for (source, scrolls) in [
            ("state name = \"\"\nTextField(\"Name\", text: $name)", false),
            ("state name = \"\"\nScrollView { TextField(\"Name\", text: $name).frame(height: 1000) }.fillWidth().fillHeight()", true),
        ] {
            let id = hosted(source);
            let rows = told(id, false).unwrap();
            assert!(crate::free(id));
            assert_eq!(rows.len(), if scrolls { 2 } else { 1 }, "{source}");
            if scrolls {
                assert_eq!(rows[0][1..3], ["Int(4294967295)", "Int(20)"]);
                assert_eq!(rows[0][16..], ["87.69", "Bool(false)"]);
            }
            let field = rows.last().unwrap();
            assert_eq!(field[1..3], ["Int(0)", "Int(10)"], "{source}");
            assert_eq!(field[7..11], ["0", "0", if scrolls { "40" } else { "200" }, "100"], "{source}");
            assert_eq!(field[12..15], [r#"Text("Name")"#, r#"Text("")"#, r#"Text("")"#], "{source}");
        }
    }

    #[test]
    fn a_named_action_still_finds_the_button_beside_its_scroll_bar() {
        let id = hosted(r#"state rows = ["One", "Two"]
            VStack(spacing: 0) {
                for row in rows key row {
                    ScrollView { Rect().frame(width: 100, height: 600) }.frame(width: 100, height: 50)
                        .onTap { emit("open", row) }.accessibilityLabel(row)
                }.onMove { rows = ["Two", "One"] }
            }"#);
        let rows = told(id, false).unwrap();
        let bar = rows.iter().find(|row| row[2] == "Int(20)").unwrap_or_else(|| panic!("{rows:?}"));
        assert!(rows.iter().any(|row| row[0] == bar[0] && row[1] != bar[1]), "{rows:?}");
        let identity = bar[0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse::<i64>().unwrap() as u64;
        assert_eq!(crate::page::follow_told(id, identity, None, Some(0)), Some(true));
        assert!(crate::free(id));
    }

    #[test]
    fn a_hosted_scroll_area_has_its_own_reader_part_and_page_step() {
        let id = hosted("ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight()");
        let rows = told(id, false).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][1..3], ["Int(4294967295)", "Int(20)"]);
        assert_eq!(rows[0][16..], ["87.69", "Bool(false)"]);
        let identity = crate::with_page_snapshot(id, |s| s.session.instances()[0].identity.0 as i64).unwrap();
        assert_eq!(rows[0][0], format!("Int({identity})"));
        let turn = |target| crate::page::queries::query(id, &[Input::Text("turnScrollBar"), Input::Int(identity), target, Input::Double(10.)]);
        assert!(turn(Input::Text("increment")).is_some());
        assert_eq!(crate::with_page_snapshot(id, |s| s.seconds), Some(10.));
        assert!(turn(Input::Double(50.)).is_some());
        assert!(crate::page::queries::query(id, &[Input::Text("turnScrollBar"), Input::Int(identity), Input::Text("increment"), Input::Double(10.), Input::Bool(false)]).is_some());
        assert!(turn(Input::Double(f64::NAN)).is_none());
        assert!(crate::page::queries::query(id, &[Input::Text("turnScrollBar"), Input::Int(-1), Input::Text("decrement"), Input::Double(11.)]).is_none());
        assert!(crate::free(id));

        let id = hosted("ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight().disabled(true)");
        let identity = crate::with_page_snapshot(id, |s| s.session.instances()[0].identity.0 as i64).unwrap();
        assert!(crate::page::queries::query(id, &[Input::Text("turnScrollBar"), Input::Int(identity), Input::Text("increment"), Input::Double(11.)]).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_presses_on_layers_and_fields_match_the_swift_recordings() {
        let document = include_str!("../../../runtime/tests/fixtures/press-layers.txt");
        let recording = include_str!("../../../runtime/tests/fixtures/press-layers-swift.txt");
        replay_presses(document, recording, 72);
    }

    #[test]
    fn hosted_drags_across_controls_match_the_swift_recordings() {
        let document = include_str!("../../../runtime/tests/fixtures/press-held.txt");
        let recording = include_str!("../../../runtime/tests/fixtures/press-held-swift.txt");
        replay_presses(document, recording, 54);
    }

    #[test]
    fn hosted_single_presses_in_and_beside_fields_match_the_swift_recordings() {
        let document = include_str!("../../../runtime/tests/fixtures/press-fields.txt");
        let recording = include_str!("../../../runtime/tests/fixtures/press-fields-swift.txt");
        let singles = recording
            .split("\n# ")
            .filter(|case| !case.contains("\nwait "))
            .map(|case| case.split("\nagain ").next().unwrap())
            .collect::<Vec<_>>()
            .join("\n# ");
        replay_presses(document, &singles, 53);
    }

    #[test]
    fn hosted_presses_across_the_scroll_bar_match_the_swift_recordings() {
        let document = include_str!("../../../runtime/tests/fixtures/press-bars.txt");
        let recording = include_str!("../../../runtime/tests/fixtures/press-bars-swift.txt");
        replay_presses(document, recording, 32);
    }

    #[test]
    fn scrolling_moves_hover_but_keeps_the_press_and_hold_on_the_original_row() {
        let document = include_str!("../../../runtime/tests/fixtures/presses.txt");
        let recording = include_str!("../../../runtime/tests/fixtures/presses-swift.txt");
        let wheels: String = recording
            .split("# ")
            .filter(|case| case.contains("\nwheel "))
            .map(|case| format!("# {case}"))
            .collect();
        replay_presses(document, &wheels, 13);
    }

    #[test]
    fn cancelling_or_replacing_a_row_press_ends_its_handler_once() {
        let document = include_str!("../../../runtime/tests/fixtures/press-fields.txt");
        let events = "# cancel and replace
press 200 10 | press(true,200,10) | text | -
cancel 0 0 | press(false,200,10) | - | -
cancel 0 0 | | - | -
press 200 10 | press(true,200,10) | text | -
press 210 10 | press(false,200,10) press(true,210,10) | text | -
up 210 10 | press(false,210,10) tap(210,10) | - | -";
        replay_presses(document, events, 6);
    }

    fn replay_presses(document: &str, recording: &str, expected_steps: usize) {
        use Input::{Bool, Double, Int, List, Null};

        let mut steps = 0;
        for case in recording.strip_prefix("# ").unwrap().split("\n# ") {
            let (name, events) = case.split_once('\n').unwrap();
            let id = crate::page::host::tests::hosted(document.trim(), 0);
            let mut logged = 0;
            let mut looks = [None; 2];
            let mut now = 0.;
            let mut pointer = None;
            for line in events.lines() {
                let (event, expected) = line.split_once(" |").unwrap();
                let (kind, point) = event.split_once(' ').unwrap();
                let mut numbers = point.split(' ').map(|s| s.parse::<f64>().unwrap());
                if kind == "wait" {
                    now += numbers.next().unwrap();
                } else {
                    pointer = Some((Double(numbers.next().unwrap()), Double(numbers.next().unwrap())));
                }
                let (x, y) = pointer.unwrap();
                let surface = [Int(300), Int(300), Double(now), Int(1), Int(1), Int(0), Null, Int(1)];
                let mut send = |inputs: &[Input<'_>]| {
                    let packet = [List(&surface), List(&[]), List(&[x, y, Int(0)]), List(inputs)];
                    let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
                    assert_eq!(answer.state, crate::DONE, "{name}: {event}");
                    let bytes = find::<Vec<u8>>(answer.id).unwrap();
                    let mut data = &bytes.strip_prefix(b"LPU1").unwrap()[1..];
                    for _ in 0..count(&mut data) {
                        let tag = *data.split_off_first().unwrap();
                        let at = count(&mut data);
                        if matches!(tag, 1 | 2) {
                            looks[tag as usize - 1] = (at != u32::MAX as usize).then_some(at);
                        }
                    }
                    assert!(crate::free(answer.id));
                    !data.is_empty()
                };
                let hover = [List(&[Int(2), x, y, Null, Bool(kind == "wheel")])];
                if kind == "down" {
                    send(&hover);
                }
                let inputs: &[Input<'_>] = match kind {
                    "move" => &hover,
                    "down" | "press" => &[List(&[Int(0), x, y, Int(1)])],
                    "cancel" => &[List(&[Int(7)])],
                    "drag" => &[List(&[Int(6), x, y, Double(3.)])],
                    "up" => &[List(&[Int(1), x, y, Null, Bool(false)])],
                    "wait" => &[List(&[Int(12), x, y])],
                    "again" => {
                        let [to_x, to_y] = [(); 2].map(|_| Double(numbers.next().unwrap()));
                        let clicks = Int(numbers.next().unwrap() as i64);
                        send(&hover);
                        send(&[List(&[Int(0), x, y, clicks])]);
                        send(&[List(&[Int(6), to_x, to_y, Double(3.)])]);
                        &[List(&[Int(1), to_x, to_y, Null, Bool(false), clicks])]
                    }
                    "wheel" => {
                        let dy = Double(numbers.next().unwrap());
                        let wheel = [Int(3), x, y, Int(0), dy, Int(0), Int(0), Bool(true), Int(0), Bool(false)];
                        assert!(send(&[List(&[Int(9), Bool(false)]), List(&wheel)]), "{name}: {event}");
                        &hover
                    }
                    _ => panic!("{line}"),
                };
                assert!(numbers.next().is_none());
                send(inputs);

                let actual = crate::with_page_snapshot(id, |s| {
                    let [pressed, hovered] = looks.map(|at| {
                        let Some(at) = at else { return "-".to_owned() };
                        s.layout.id(s.session, s.layout.element(at).unwrap())
                    });
                    let log = s.session.values().text(s.session.state()[0]).unwrap();
                    let added = &log[logged..];
                    logged = log.len();
                    format!("{added} | {pressed} | {}", if pressed == hovered { "-" } else { &hovered })
                }).unwrap();
                assert_eq!(actual, expected, "{name}: {event}");
                steps += 1;
            }
            assert!(crate::free(id));
        }
        assert_eq!(steps, expected_steps);
    }

    #[test]
    fn hosted_double_clicks_match_the_swift_recordings() {
        let presses = include_str!("../../../runtime/tests/fixtures/presses.txt");
        let press_recording = include_str!("../../../runtime/tests/fixtures/presses-swift.txt");
        let fields = include_str!("../../../runtime/tests/fixtures/press-fields.txt");
        let field_recording = include_str!("../../../runtime/tests/fixtures/press-fields-swift.txt");
        for (document, recording, steps) in [(presses, press_recording, 41), (fields, field_recording, 56)] {
            let doubles: String = recording
                .split("# ")
                .filter(|case| case.contains("\nagain "))
                .map(|case| format!("# {case}"))
                .collect();
            replay_presses(document, &doubles, steps);
        }
    }

    #[test]
    fn qa_second_click_release_order_matches_swift_recording() {
        use Input::{Bool, Double, Int, List, Null};

        let presses = include_str!("../../../runtime/tests/fixtures/presses.txt");
        let press_recording = include_str!("../../../runtime/tests/fixtures/presses-swift.txt");
        let fields = include_str!("../../../runtime/tests/fixtures/press-fields.txt");
        let field_recording = include_str!("../../../runtime/tests/fixtures/press-fields-swift.txt");
        let mut failures = Vec::new();
        for (document, recording, case, a, b) in [
            (presses, press_recording, "a row with a button in it: two clicks on the button", 150., 140.),
            (presses, press_recording, "a row with a button in it: two clicks on the row", 30., 140.),
            (fields, field_recording, "a disabled text field in a row: two clicks", 20., 150.),
        ] {
            let fixture = recording.strip_prefix("# ").unwrap().split("\n# ")
                .find(|group| group.lines().next()==Some(case)).unwrap();
            let expected = fixture.lines().find(|line| line.starts_with("again ")).unwrap()
                .split_once(" | ").unwrap().1.split_once(" | ").unwrap().0.to_owned();
            let id = crate::page::host::tests::hosted(document.trim(), 0);
            let surface = [Int(300), Int(300), Int(0), Int(1), Int(1), Int(0), Null, Int(1)];
            let (x,y) = (Double(a),Double(b));
            let send = |events: &[Input<'_>]| {
                let packet = [List(&surface), List(&[]), List(&[x,y,Int(0)]), List(events)];
                let reply=dispatch(id,Some(&[b"LPI1",&written(&packet)[..]].concat()));
                assert_eq!(reply.state,crate::DONE,"{case}");
                assert!(crate::free(reply.id));
            };
            let log = || crate::with_page_snapshot(id, |s| {
                s.session.values().text(s.session.state()[0]).unwrap().to_owned()
            }).unwrap();
            send(&[List(&[Int(2), x, y, Null, Bool(false)])]);
            send(&[List(&[Int(0),x,y,Int(1)])]);
            send(&[List(&[Int(1),x,y,Null,Bool(false)])]);
            let pre=log();
            assert!(pre.contains("press(true")&&pre.contains("press(false"),"{case}: {pre}");
            send(&[List(&[Int(0),x,y,Int(2)])]);
            send(&[List(&[Int(6),x,y,Double(3.)])]);
            send(&[List(&[Int(8),x,y,Int(2)]),List(&[Int(1),x,y,Null,Bool(false)])]);
            let after=log();
            let actual=after.strip_prefix(&pre).unwrap().strip_prefix(" ").unwrap();
            println!("{case}: expected {expected:?}; actual {actual:?}");
            assert!(crate::free(id));
            if actual != expected { failures.push((case, actual.to_owned(), expected)); }
        }
        assert!(failures.is_empty(), "{failures:?}");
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

    const MOVE_ROWS: &str = r#"state rows = ["a", "b", "c", "d"]
        VStack(spacing: 0) {
            for row in rows key row {
                Rect().frame(width: 200, height: 40).id(row).onTap { emit("tap", row) }
            }.onMove { emit("move", from, to) }
            Spacer()
        }"#;

    fn row_input(id: u64, now: f64, event: &[Input<'_>]) {
        use Input::{Int, List, Text};
        let mut surface = small_surface(now);
        surface[1] = Int(200);
        requested(id, &[Text("render"), List(&surface), List(&[])]);
        if !event.is_empty() {
            hosted_input(id, &surface, 0., 0., &[List(event)]).unwrap();
        }
    }

    fn lifted_frames(id: u64) -> Option<(Frame, Frame)> {
        crate::with_page_snapshot(id, |s| {
            (0..s.session.instances().len()).find_map(|i| {
                let e = s.layout.element(i)?;
                let offset = s.layout.lifted_offset(e)?;
                let slot = s.layout.shifted_frame(e);
                (slot.width > 0. && slot.height > 0.).then_some((slot, Frame {
                    x: slot.x + offset.x, y: slot.y + offset.y, ..slot
                }))
            })
        }).unwrap()
    }

    #[test]
    fn pressing_a_row_keeps_the_editor_until_lift() {
        use Input::{Bool, Int, Null, Text};
        install_field_host();
        let rows = MOVE_ROWS.replace("for row", "TextField(\"Name\", text: $draft).frame(width: 200, height: 40)\nfor row");
        let id = hosted(&format!("state draft = \"\"\n{rows}"));
        let down = |y| {
            row_input(id, 0., &[Int(0), Int(100), Int(y), Int(1)]);
            row_input(id, 0., &[Int(16), Null, Int(100), Int(y), Int(1), Bool(false)]);
        };
        let up = |y| row_input(id, 0., &[Int(1), Int(100), Int(y), Null, Bool(false)]);
        let editing = || super::super::queries::query(id, &[Text("editing")]).unwrap();
        down(20);
        up(20);
        let field = editing();
        assert!(!field.is_empty());
        down(60);
        assert_eq!(editing(), field);
        row_input(id, 0., &[Int(6), Int(100), Int(112), Int(4)]);
        assert!(lifted_frames(id).is_some());
        up(112);
        assert!(lifted_frames(id).is_some());
        assert!(crate::free(id));
    }

    #[test]
    fn row_lift_follows_the_pointer_then_lands_in_the_gap() {
        use Input::{Bool, Int, Null};
        use loom_runtime::display::Step;
        install_field_host();
        let id = hosted(&format!("{MOVE_ROWS}.background(.card)"));
        row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
        row_input(id, 0., &[Int(6), Int(100), Int(70), Int(4)]);
        let left = 1. - loom_motion::Curve::named("default", 0.25, 0.).progress(0.1);
        for (now, y) in [(0., 0.), (0.05, 33.3), (0.07, 41.4), (0.1, 47.1), (0.2, 50.), (0.25, 50.)] {
            row_input(id, now, &[]);
            let (slot, at) = lifted_frames(id).unwrap();
            assert!((at.y - y).abs() <= 0.1, "{now}: {at:?}");
            if let Some((_, shift)) = [(0., -40.), (0.1, -40. * left), (0.25, 0.)].into_iter().find(|&(t, _)| t == now) {
                let gap = crate::with_page_snapshot(id, |s| s.display.drawing().unwrap().commands.iter().find_map(|cmd| match cmd.step {
                    Step::Fill { shell, .. } if shell.frame.height == 40. => Some(shell.frame.y),
                    _ => None,
                })).unwrap().unwrap();
                assert!((gap - slot.y - shift).abs() < 0.001, "{now}: {gap} {slot:?}");
            }
        }
        row_input(id, 1., &[Int(1), Int(100), Int(70), Null, Bool(false)]);
        let (_, at) = lifted_frames(id).unwrap();
        assert_eq!(at.y, 50.);
        row_input(id, 1.1, &[]);
        assert!((lifted_frames(id).unwrap().1.y - (40. + 10. * left)).abs() < 0.001);
        row_input(id, 1.25, &[]);
        assert!(lifted_frames(id).is_none());
        let y = crate::with_page_snapshot(id, |s| {
            (0..s.session.instances().len()).filter_map(|i| s.layout.element(i))
                .find(|&e| s.layout.id(s.session, e) == "a")
                .map(|e| s.layout.shifted_frame(e).y)
        }).unwrap();
        assert_eq!(y, Some(40.));
        assert!(crate::free(id));
    }

    #[test]
    fn row_lift_and_gap_stay_aligned_below_a_pinned_section_header() {
        use Input::{Bool, Int, Null, Text};
        let id = hosted(r#"VStack(alignment: .leading, spacing: 0) {
            ScrollView { List(spacing: 0) {
                for n in range(12) key n {
                    if n == 0 { Rect().fill(.accent).fillWidth().frame(height: 30).sticky().id("header").moveDisabled(true) }
                    else { Rect().fill(.card).fillWidth().frame(height: 40).id("\(n)") }
                }.onMove {}
            }.background(.card) }.frame(width: 200, height: 160)
            Spacer()
        }"#);
        let y = |name| {
            let frame = crate::page::queries::query(id, &[Text("rect"), Text(name), Bool(true)]).unwrap();
            f64::from_le_bytes(frame[8..16].try_into().unwrap())
        };
        row_input(id, 0., &[]);
        let header = y("header");
        let before = y("2");
        row_input(id, 0., &[Int(3), Int(100), Int(55), Int(0), Int(-50), Int(0), Int(0), Bool(true), Int(0), Bool(false)]);
        row_input(id, 0.1, &[]);
        assert_eq!(y("header"), header);
        let start = y("2");
        assert!(start < before);
        let target = y("4");
        row_input(id, 0.1, &[Int(0), Int(100), Input::Double(start + 20.), Int(1)]);
        row_input(id, 0.1, &[Int(6), Int(100), Input::Double(target + 26.), Int(4)]);
        row_input(id, 0.4, &[]);
        assert_eq!(row_motion(id), (true, Some(4)));
        let (gap, lifted) = lifted_frames(id).unwrap();
        let scroll = before - start;
        assert!((gap.y - scroll - target).abs() < 0.01, "{gap:?}, scrolled by {scroll}, expected {target}");
        assert!((lifted.y - scroll - target - 6.).abs() < 0.01, "{lifted:?}, scrolled by {scroll}, expected {}", target + 6.);
        assert_eq!(y("header"), header);
        row_input(id, 0.4, &[Int(1), Int(100), Input::Double(target + 26.), Null, Bool(false)]);
        row_input(id, 0.8, &[]);
        assert!(lifted_frames(id).is_none());
        assert_eq!(y("header"), header);
        assert!(crate::free(id));
    }

    #[test]
    fn row_lift_keeps_the_grab_point_in_lists_chips_and_grids() {
        use Input::Int;
        install_field_host();
        let id = hosted(MOVE_ROWS);
        row_input(id, 0., &[Int(0), Int(100), Int(10), Int(1)]);
        row_input(id, 0., &[Int(6), Int(100), Int(60), Int(4)]);
        row_input(id, 1., &[]);
        let at = lifted_frames(id).unwrap().1;
        assert_eq!((at.x, at.y), (0., 50.));
        row_input(id, 1., &[Int(6), Int(130), Int(110), Int(4)]);
        row_input(id, 2., &[]);
        let at = lifted_frames(id).unwrap().1;
        assert_eq!((at.x, at.y), (0., 100.));
        assert!(crate::free(id));
        let id = hosted(&MOVE_ROWS.replace(".onMove {", ".onMove(hold: true) {"));
        row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
        for y in [20, 50] {
            row_input(id, 1., &[Int(6), Int(130), Int(y), Int(4)]);
            let at = lifted_frames(id).unwrap().1;
            assert_eq!((at.x, at.y, at.height), (0., 0., 40.));
        }
        row_input(id, 2., &[]);
        let at = lifted_frames(id).unwrap().1;
        assert_eq!((at.x, at.y), (0., 30.));
        assert!(crate::free(id));
        let chips = r#"VStack(spacing: 0) { HStack(spacing: 0) {
            for chip in ["a", "b", "c", "d"] key chip { Rect().frame(width: 50, height: 40).id(chip).onTap { emit("tap", chip) } }.onMove { emit("move", from, to) }
        } Spacer() }"#;
        let grid = r#"Grid(columns: 2, spacing: 0) {
            for cell in ["a", "b", "c", "d"] key cell { Rect().frame(width: 100, height: 100).id(cell) }.onMove { emit("move", from, to) }
        }"#;
        let wrap = r#"state chips = [["id": "a", "width": 50], ["id": "b", "width": 100], ["id": "c", "width": 100], ["id": "d", "width": 50]]
        Wrap(spacing: 0) {
            for chip in chips key chip.id { Rect().frame(width: chip.width, height: 40).id(chip.id) }.onMove { emit("move", from, to) }
        }.frame(width: 200)"#;
        for (page, down, first, last, expected) in [
            (chips, (25, 20), Some((25, 120)), (130, 30), (105., 0.)),
            (grid, (50, 50), Some((52, 52)), (150, 160), (100., 110.)),
            (wrap, (100, 20), None, (100, 60), (50., 40.)),
        ] {
            let id = hosted(page);
            row_input(id, 0., &[Int(0), Int(down.0), Int(down.1), Int(1)]);
            if let Some((x, y)) = first {
                row_input(id, 0., &[Int(6), Int(x), Int(y), Int(4)]);
                assert!(lifted_frames(id).is_none());
            }
            row_input(id, 0., &[Int(6), Int(last.0), Int(last.1), Int(4)]);
            row_input(id, 1., &[]);
            let (slot, at) = lifted_frames(id).unwrap();
            assert_eq!((at.x, at.y), expected, "{page}");
            if page == wrap { assert_eq!(slot.x, 0.); }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn row_lift_slides_only_the_neighbour_into_the_first_slot() {
        use Input::Int;
        use loom_runtime::display::{Effect, Step};
        install_field_host();
        for held in [false, true] {
            let source = MOVE_ROWS.replace("Rect()", "Rect().fill(.accent)")
                .replace(".onMove {", &format!(".onMove(hold: {held}) {{"));
            let id = hosted(&source);
            let now = if held { 1. } else { 0. };
            row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
            row_input(id, now, &[Int(6), Int(100), Int(60), Int(4)]);
            row_input(id, now, &[]);
            let shifts = || crate::with_page_snapshot(id, |s| {
                s.display.drawing().unwrap().commands.iter().filter_map(|cmd| match cmd.step {
                    Step::Group { effect: Effect::Transform(t), .. } if t.ty > 0. => {
                        let key = s.session.instances()[cmd.instance as usize].row_key.unwrap();
                        assert_eq!(s.session.values().text(key).unwrap(), "b");
                        Some(t.ty)
                    }
                    _ => None,
                }).collect::<Vec<_>>()
            }).unwrap();
            assert_eq!(shifts(), [40.], "held: {held}");
            row_input(id, now + 0.21, &[]);
            if held { assert!(shifts().is_empty()); } else { assert!(matches!(shifts().as_slice(), [t] if *t < 40.)); }
            row_input(id, now + 0.26, &[]);
            assert!(shifts().is_empty());
            assert!(!crate::with_page_snapshot(id, |s| s.moves_on).unwrap());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn row_drag_uses_the_matching_scroll_ancestor() {
        use Input::Int;
        use loom_runtime::layout::tree::Kind;
        install_field_host();
        for (stack, vertical, height) in [("VStack", true, 800), ("HStack", false, 40)] {
            let id = hosted(&format!(r#"ScrollView {{ VStack(alignment: .leading, spacing: 0) {{
                ScrollView(.horizontal) {{ {stack}(spacing: 0) {{
                    for n in range(20) key n {{ Rect().frame(width: 40, height: 40) }}.onMove {{}}
                }} }}.frame(width: 160, height: {height})
                Rect().frame(width: 160, height: 400)
            }} }}.frame(width: 200, height: 200)"#));
            row_input(id, 0., &[Int(0), Int(20), Int(20), Int(1)]);
            let (x, y) = if vertical { (20, 210) } else { (170, 20) };
            row_input(id, 0., &[Int(6), Int(x), Int(y), Int(4)]);
            let handle = find::<PageHandle>(id).unwrap();
            {
                let guard = handle.lock().unwrap();
                let page = &guard.as_ref().unwrap().page;
                assert!(page.lifted_row_hole().is_some(), "{stack}");
                let snapshot = page.snapshot().unwrap();
                for (axis, kind) in [(true, Kind::Scroll), (false, Kind::HScroll)] {
                    let scroll = snapshot.session.instances().iter().find(|item| item.kind == kind as u8).unwrap();
                    let offset = page.scroll_offsets(scroll.identity).unwrap().0;
                    assert_eq!(if axis { offset.y > 0. } else { offset.x > 0. }, axis == vertical, "{stack}, {kind:?}");
                }
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn row_drag_skips_a_pager_and_scrolls_an_outer_horizontal_scroll_view() {
        use Input::Int;
        install_field_host();
        let standalone = hosted(r#"
            state p = 0
            VStack(alignment: .leading, spacing: 0) {
                Pager(selection: $p) {
                    HStack(spacing: 0) {
                        for n in range(5) key n { Rect().frame(width: 40, height: 40) }.onMove {}
                    }
                    Rect().fillWidth().fillHeight()
                }.frame(width: 200, height: 40).id("pager")
                Spacer()
            }.frame(width: 200, height: 200)
        "#);
        row_input(standalone, 0., &[Int(0), Int(20), Int(20), Int(1)]);
        row_input(standalone, 0., &[Int(6), Int(210), Int(20), Int(4)]);
        {
            let handle = find::<PageHandle>(standalone).unwrap();
            let guard = handle.lock().unwrap();
            let page = &guard.as_ref().unwrap().page;
            assert!(page.lifted_row_hole().is_some());
            let pager = page.named_instance("pager").unwrap();
            let id = page.session().instances()[pager as usize].identity;
            assert_eq!(page.scroll_offsets(id).unwrap().0.x, 0.);
        }
        assert!(crate::free(standalone));

        let nested = hosted(r#"
            state p = 0
            VStack(alignment: .leading, spacing: 0) {
                ScrollView(.horizontal) {
                    HStack(spacing: 0) {
                        Pager(selection: $p) {
                            HStack(spacing: 0) {
                                for n in range(6) key n { Rect().frame(width: 40, height: 40) }.onMove {}
                            }
                            Rect().fillWidth().fillHeight()
                        }.frame(width: 240, height: 40).id("pager")
                        Rect().frame(width: 200, height: 40)
                    }
                }.frame(width: 160, height: 40).id("outer")
                Spacer()
            }.frame(width: 200, height: 200)
        "#);
        row_input(nested, 0., &[Int(0), Int(20), Int(20), Int(1)]);
        row_input(nested, 0., &[Int(6), Int(170), Int(20), Int(4)]);
        {
            let handle = find::<PageHandle>(nested).unwrap();
            let guard = handle.lock().unwrap();
            let page = &guard.as_ref().unwrap().page;
            assert!(page.lifted_row_hole().is_some());
            let offset_of = |name: &str| {
                let at = page.named_instance(name).unwrap();
                let id = page.session().instances()[at as usize].identity;
                page.scroll_offsets(id).unwrap().0.x
            };
            assert_eq!(offset_of("pager"), 0.);
            assert!(offset_of("outer") > 0.);
        }
        assert!(crate::free(nested));
    }

    #[test]
    fn row_lift_follows_a_scroll_path_and_stops_at_the_start_of_a_strip() {
        use Input::{Bool, Int};
        install_field_host();
        let id = hosted(r#"state y = 0
        ZStack(alignment: .topLeading) {
            ScrollView(offset: $y) { Rect().frame(height: 2000).fillWidth().onTap { emit("page") } }.fillWidth().fillHeight().id("scroll")
            VStack(spacing: 0) { for row in ["a", "b", "c"] key row { Rect().frame(width: 100, height: 40).id(row) }.onMove { emit("move", from, to) } }
                .offset(y: 200).scrollPath(offset: 0, at: [0, 200], y: [200, 0])
        }.fillWidth().fillHeight()"#);
        row_input(id, 0., &[Int(3), Int(50), Int(10), Int(0), Int(-200), Int(0), Int(0), Bool(true), Int(0), Bool(false)]);
        row_input(id, 0.001, &[Int(0), Int(50), Int(10), Int(1)]);
        row_input(id, 0.001, &[Int(6), Int(50), Int(100), Int(4)]);
        row_input(id, 2., &[]);
        let at = lifted_frames(id).unwrap().1;
        assert_eq!((at.x, at.y), (0., 90.));
        assert!(crate::free(id));
        let id = hosted(r#"VStack(alignment: .leading, spacing: 0) {
            ScrollView(.horizontal) { HStack(spacing: 0) {
                for chip in range(20) key chip { Rect().frame(width: 50, height: 40).id("\(chip)") }.onMove { emit("move", from, to) }
            } }.frame(width: 160, height: 40)
            Spacer()
        }"#);
        row_input(id, 0., &[Int(0), Int(25), Int(20), Int(1)]);
        for x in [60, 172, -500] {
            row_input(id, 0., &[Int(6), Int(x), Int(20), Int(4)]);
        }
        row_input(id, 1., &[]);
        let at = lifted_frames(id).unwrap().1;
        assert_eq!((at.x, at.y, at.width), (0., 0., 50.));
        assert!(crate::free(id));
    }

    #[test]
    fn row_lift_does_not_slide_recycled_rows_across_the_list() {
        use Input::Int;
        use loom_runtime::display::{Effect, Step};
        use loom_runtime::layout::tree::Kind;
        install_field_host();
        let id = hosted(r#"VStack(spacing: 0) {
            ScrollView { List(spacing: 0) {
                for row in range(400) key row { Rect().fill(.accent).frame(width: 200, height: 40).id("\(row)") }.onMove { emit("move", from, to) }
            } }.frame(width: 200, height: 160)
            Rect().frame(width: 200, height: 40)
        }"#);
        row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
        let mut slides = 0;
        for step in 0..60 {
            row_input(id, step as f64 * 0.01, &[Int(6), Int(100), Int(200), Int(4)]);
            row_input(id, (step + 1) as f64 * 0.01, &[]);
            crate::with_page_snapshot(id, |s| {
                for command in &s.display.drawing().unwrap().commands {
                    if let Step::Group { effect: Effect::Transform(t), .. } = command.step
                        && s.session.instances()[command.instance as usize].kind == Kind::Group as u8
                    {
                        assert!(t.ty.abs() <= 80., "{step}: {t:?}");
                        slides += 1;
                    }
                }
            }).unwrap();
        }
        assert!(slides > 0);
        assert!(crate::free(id));
    }

    #[test]
    fn row_lift_draws_the_card_over_its_background_and_clips_at_the_nearest_rounded_parent() {
        use Input::Int;
        use loom_runtime::display::{Effect, Step};
        install_field_host();
        let rows = MOVE_ROWS.split_once("VStack").unwrap().1;
        let head = MOVE_ROWS.split_once("VStack").unwrap().0;
        for (outer, inner, expected, radius) in [
            ("", "", &["background"][..], 0.),
            (".background(.accent)", ".background(.card)", &["accent", "card"], 0.),
            (".background(.accent)", ".background(.unknownRowCard)", &["background", "accent"], 0.),
            ("", ".background(.accent)", &["background", "accent"], 0.),
            (".clip().cornerRadius(9)", ".cornerRadius(5)", &["background"], 9.),
            ("", ".clip().cornerRadius(3)", &["background"], 3.),
        ] {
            let id = hosted(&format!("{head}VStack(spacing: 0) {{ VStack{rows}{inner} }}{outer}"));
            let card = || crate::with_page_snapshot(id, |s| {
                s.display.drawing().unwrap().commands.iter().rev().find_map(|cmd| match cmd.step {
                    Step::Group { effect: Effect::Clip(shell), .. } if shell.radii[0] > 0. => Some(shell),
                    _ => None,
                })
            }).unwrap();
            row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
            row_input(id, 0., &[Int(6), Int(100), Int(70), Int(4)]);
            row_input(id, 0.1, &[]);
            crate::with_page_snapshot(id, |s| {
                let commands = &s.display.drawing().unwrap().commands;
                let fills = commands.iter().filter_map(|cmd| match cmd.step {
                    Step::Fill { shell, color } if shell.frame.height == 40. => Some(color),
                    _ => None,
                }).collect::<Vec<_>>();
                assert_eq!(fills, expected.iter().map(|name| s.layout.theme.token(name)).collect::<Vec<_>>());
            }).unwrap();
            let clip = card();
            assert_eq!(clip.map_or(0., |c| c.radii[0]), radius);
            if let Some(clip) = clip {
                let progress = loom_motion::Curve::named("easeOut", 0.18, 0.).progress(0.1);
                row_input(id, 0.25, &[]);
                let settled = card().unwrap();
                assert_eq!(settled.radii, clip.radii);
                let shift = clip.frame.y - settled.frame.y;
                assert!((shift - 40. * (1. - progress)).abs() < 0.001, "{clip:?} {settled:?}");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn row_lift_leaves_held_rows_and_horizontal_chips_clear() {
        use Input::Int;
        use loom_runtime::display::Step;
        install_field_host();
        for (stack, hold, x, y) in [("HStack", false, 158, 20), ("VStack", true, 20, 70)] {
            let id = hosted(&format!(r#"VStack(spacing: 0) {{
                {stack}(spacing: 0) {{
                    for n in range(3) key n {{ Rect().frame(width: 50, height: 40) }}.onMove(hold: {hold}) {{ }}
                }}.background(.accent)
                Spacer()
            }}"#));
            row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
            if hold { row_input(id, 1., &[Int(6), Int(100), Int(20), Int(4)]); }
            row_input(id, 1., &[Int(6), Int(x), Int(y), Int(4)]);
            row_input(id, 2., &[]);
            assert!(lifted_frames(id).is_some(), "{stack}");
            crate::with_page_snapshot(id, |s| {
                assert!(!s.display.drawing().unwrap().commands.iter().any(|cmd| {
                    matches!(cmd.step, Step::Fill { shell, .. } if shell.frame.width == 50. && shell.frame.height == 40.)
                }));
            }).unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn row_lift_cancellation_releases_the_temporary_order() {
        use Input::Int;
        install_field_host();
        let id = hosted(MOVE_ROWS);
        row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
        row_input(id, 0., &[Int(6), Int(100), Int(100), Int(4)]);
        let order = || crate::with_page_snapshot(id, |s| s.session.instances().iter()
            .find_map(|item| s.session.display_order(item.identity).map(<[u32]>::to_vec))).unwrap();
        assert_eq!(order(), Some(vec![1, 2, 0, 3]));
        row_input(id, 0.1, &[Int(7)]);
        row_input(id, 1., &[]);
        assert!(lifted_frames(id).is_none());
        assert_eq!(order(), None);
        assert!(crate::free(id));
    }

    #[test]
    fn ending_the_press_after_release_ends_the_landing_of_a_row_that_has_moved() {
        use Input::{Bool, Int, Null};
        let document = MOVE_ROWS.replace("emit(\"move\", from, to)", "destination = to");
        let id = hosted(&format!("state destination = -1\n{document}"));
        row_input(id, 0., &[Int(0), Int(100), Int(20), Int(1)]);
        row_input(id, 0., &[Int(6), Int(100), Int(100), Int(4)]);
        row_input(id, 0.1, &[Int(1), Int(100), Int(100), Null, Bool(false)]);
        assert!(lifted_frames(id).is_some());
        assert_eq!(slot(id, 0), "2");
        row_input(id, 0.1, &[Int(7)]);
        assert_eq!(slot(id, 0), "2");
        assert!(lifted_frames(id).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn a_row_held_past_the_edge_goes_on_scrolling_its_list() {
        use Input::{Bool, Double, Int, List, Null, Text};
        use loom_runtime::layout::tree::Kind;
        install_field_host();
        let release = [Int(1), Double(20.), Double(20.), Null, Bool(false)];
        let endings: [&[Input<'_>]; 3] = [&[Int(4), Text("escape"), Bool(false)], &[Int(7)], &release];
        for (scroll, stack, vertical) in [("ScrollView", "VStack", true), ("ScrollView(.horizontal)", "HStack", false)] {
            for ending in endings {
                let id = hosted(&format!(r#"state log = ""
                {scroll} {{ {stack}(spacing: 0) {{
                    for n in range(20) key n {{ Rect().frame(width: 40, height: 40) }}.onMove {{ log = "\(from)>\(to)" }}
                }} }}.frame(width: 160, height: 160)"#));
                let now = std::cell::Cell::new(2.);
                let draw = |seconds: f64| {
                    now.set(now.get() + seconds);
                    let surface = [Int(160), Int(160), Double(now.get()), Int(1), Int(1), Int(0), Null, Int(1)];
                    requested(id, &[Text("render"), List(&surface), List(&[])]);
                    surface
                };
                let hear = |event: &[Input<'_>]| hosted_input(id, &draw(0.01), 0., 0., &[List(event)]).unwrap();
                let point = |main: f64| if vertical { [Double(20.), Double(main)] } else { [Double(main), Double(20.)] };
                let drag = |main| {
                    let [x, y] = point(main);
                    hear(&[Int(6), x, y, Double(3.)])
                };
                let state = || {
                    let handle = find::<PageHandle>(id).unwrap();
                    let guard = handle.lock().unwrap();
                    let page = &guard.as_ref().unwrap().page;
                    let snapshot = page.snapshot().unwrap();
                    let scrolls = [Kind::Scroll as u8, Kind::HScroll as u8];
                    let list = snapshot.session.instances().iter().find(|item| scrolls.contains(&item.kind)).unwrap();
                    let offset = page.scroll_offsets(list.identity).unwrap().0;
                    let due = page.motion_schedule().1;
                    (if vertical { offset.y } else { offset.x }, page.lifted_row_hole(), due <= now.get() + 0.0501)
                };
                let is_reordered = || crate::with_page_snapshot(id, |s| s.session.instances().iter().any(|item| s.session.display_order(item.identity).is_some())).unwrap();
                let rest = |times: usize| {
                    (0..times).for_each(|_| { draw(0.051); });
                    state()
                };
                let [x, y] = point(20.);
                hear(&[Int(0), x, y, Int(1)]);
                drag(60.);
                drag(170.);
                assert_eq!(state(), (10., Some(4), true), "{stack}");
                draw(0.02);
                assert_eq!(state().0, 10., "a frame before its time");
                assert_eq!(rest(1), (20., Some(4), true));
                assert_eq!(rest(5), (70., Some(6), true));
                drag(300.);
                assert_eq!(state().0, 210.);
                assert_eq!(rest(2).0, 258., "24 points at most");
                drag(100.);
                assert_eq!(rest(60), (258., Some(8), false), "back in the list");
                drag(-5.);
                assert_eq!(rest(1).0, 248.);
                drag(170.);
                assert_eq!(rest(1).1, Some(10));
                assert!(is_reordered());
                hear(ending);
                assert_eq!(rest(60), (268., None, false));
                let drops = ending.len() == release.len();
                assert_eq!((is_reordered(), &*slot(id, 0)), (drops, if drops { "0>10" } else { "" }));
                hear(&[Int(0), x, y, Int(1)]);
                drag(60.);
                drag(5_000.);
                assert_eq!(rest(60), (640., Some(19), false), "the end of the list");
                assert!(crate::free(id));
            }
        }
    }

    #[test]
    fn a_dragged_row_and_a_cleared_token_field_are_reported_apart() {
        use Input::{Int, Text};
        let id = open(r#"state added = false
        state query = "bob"
        VStack(spacing: 0) {
            for n in [0, 1] key n { Rect().frame(width: 200, height: 30) }.onMove {}
            TokenField("", text: $query, tokens: added ? [["id": 1, "title": "Ann"]] : []).frame(width: 150, height: 40)
        }"#);
        let flags = || {
            let answer = crate::page::motion(id);
            let byte = find::<Vec<u8>>(answer.id).unwrap()[0];
            assert!(crate::free(answer.id));
            byte & 0b110_0000
        };
        asked(id, &[Int(0), Int(100), Int(15), Int(1)]);
        asked(id, &[Int(6), Int(100), Int(45), Int(3)]);
        assert_eq!(flags(), 32);
        asked(id, &[Int(7)]);
        assert_eq!(flags(), 0);
        let cleared = || crate::page::queries::query(id, &[Text("cleared")]).unwrap();
        assert_eq!(cleared(), 0u32.to_le_bytes());
        let typed = || crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[1]).unwrap().to_owned()).unwrap();
        assert_eq!(typed(), "bob");
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let size = loom_runtime::layout::box_model::Size { width: 10., height: 16. };
            let answers = (0..8).map(|instance| ((instance, 1, 150f64.to_bits()), loom_runtime::layout::engine::TextAnswer { size, reusable: true }));
            live.metrics.texts.insert("Ann".into(), answers.collect());
            let added = loom_runtime::session::Event::Set(loom_runtime::model::SlotId(0), Input::Bool(true));
            perform(live, live.surface, &[added], &[], Output::Advance).unwrap();
        }
        assert_eq!(flags(), 64);
        assert_eq!(cleared()[..4], 1u32.to_le_bytes());
        assert_eq!(flags(), 0);
        assert_eq!(typed(), "");
        assert!(crate::free(id));
    }

    fn host_row_ranges(id: u64) -> Option<Vec<[usize; 4]>> {
        let list = crate::with_page_snapshot(id, |s| {
            s.session.instances().iter().position(|item| item.kind == loom_runtime::layout::tree::Kind::ForEach as u8).unwrap()
        }).unwrap();
        let packet = crate::page::queries::query(id, &[Input::Text("hostElements"), Input::Null]).unwrap();
        let mut rows = &packet[25..];
        assert!(count(&mut rows) > list);
        for _ in 0..list {
            assert_eq!(rows[12] & 0b110101, 0);
            rows = &rows[13..];
        }
        let flags = rows[12];
        rows = &rows[13..];
        assert_eq!(flags & 17, 0);
        (flags & 32 != 0).then(|| (0..count(&mut rows)).map(|_| std::array::from_fn(|_| count(&mut rows))).collect())
    }

    #[test]
    fn row_ranges_arrive_after_layout_even_when_the_host_already_read_the_tree() {
        use crate::page::{Output, motion_tests::packet, step};
        let document = test_document(r#"VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                for chip in [30, 60, 90] key chip {
                    Rect().frame(width: chip, height: 40)
                }.onMove { emit("move", from, to) }
            }
            Spacer()
        }.frame(width: 200)"#);
        let id = crate::page::host::tests::deferred_document(&document, 1);
        assert_eq!(host_row_ranges(id), None);
        let query = |args: &[Input<'_>]| crate::page::queries::query(id, args).unwrap();
        let snapshot = query(&[Input::Text("hostElements"), Input::Null]);
        let revision = i64::from_le_bytes(snapshot[16..24].try_into().unwrap());
        let list = crate::with_page_snapshot(id, |s| s.session.instances().iter()
            .find(|item| item.kind == loom_runtime::layout::tree::Kind::ForEach as u8).unwrap().identity.0).unwrap();
        let retry = || query(&[Input::Text("hostElements"), Input::Int(revision)]);
        let frames = |since| query(&[Input::Text("hostFrames"), Input::Int(since)]);
        assert_eq!(retry().len(), 24);
        assert_eq!(step(id, Some(&packet(None, None)), Output::Advance).state, crate::DONE);
        assert_eq!(frames(revision)[0], 0);
        let reply = retry();
        assert_eq!(&reply[16..24], &snapshot[16..24]);
        assert_eq!(&reply[24..32], &list.to_le_bytes());
        let mut ranges = &reply[32..];
        assert_eq!(count(&mut ranges), 1);
        assert_eq!(retry().len(), 24);
        assert_eq!(frames(revision)[0], 24);
        assert_eq!(frames(0)[0], 0);
        assert_eq!(std::array::from_fn::<_, 4, _>(|_| count(&mut ranges)), [0, 2, 0, 2]);
        assert!(ranges.is_empty());
        assert!(crate::free(id));
    }

    fn host_ranges_after_resizing_a_displayed_list(size: usize) {
        use crate::page::{Output, motion_tests::packet, step};
        use loom_runtime::{model::SlotId, session::Event};
        let document = test_document(r#"state rows = 3
            ScrollView { List(spacing: 0) {
                for n in range(rows) key n { Rect().frame(width: 100, height: 20) }.onMove {}
            } }.frame(width: 200, height: 120)"#);
        let id = crate::page::host::tests::deferred_document(&document, 1);
        let layout = || assert_eq!(step(id, Some(&packet(None, None)), Output::Advance).state, crate::DONE);
        layout();
        assert_eq!(host_row_ranges(id), Some(vec![[0, 2, 0, 2]]));
        let third = crate::with_page_snapshot(id, |s| {
            let at = s.session.instances().len() - 1;
            let frame = s.layout.shifted_frame(s.layout.element(at).unwrap());
            Point { x: frame.x + 10., y: frame.y + 10. }
        }).unwrap();
        let handle = find::<PageHandle>(id).unwrap();
        let keeps = || handle.lock().unwrap().as_mut().unwrap().page.row_keeps_focus(third).unwrap();
        use loom_runtime::controls::gesture::Reach;
        let finger = || crate::window_finger(id, third, false).unwrap();
        assert!(keeps());
        assert_eq!(finger(), Reach::AfterHold);
        handle.lock().unwrap().as_mut().unwrap().page.with_session(|s| {
            s.step(&[Event::Set(SlotId(0), Input::Int(size as i64))])
        }).unwrap();
        assert!(!keeps());
        assert_eq!(finger(), Reach::Scroll);
        assert_eq!(host_row_ranges(id), None);
        layout();
        assert_eq!(host_row_ranges(id), Some(vec![[0, size - 1, 0, size - 1]]));
        assert!(crate::free(id));
    }

    #[test]
    fn row_ranges_wait_for_layout_after_a_displayed_list_shrinks() {
        host_ranges_after_resizing_a_displayed_list(1);
    }

    #[test]
    fn row_ranges_wait_for_layout_after_a_displayed_list_grows() {
        host_ranges_after_resizing_a_displayed_list(5);
    }

    #[test]
    fn move_ranges_separate_fixed_rows_and_action_names_follow_the_list_axis() {
        let id = open(r#"HStack(spacing: 0) {
            for n in range(8) key n {
                Rect().frame(width: 20, height: 40).moveDisabled(n == 6)
            }.onMove { }
        }"#);
        crate::with_page_snapshot(id, |s| {
            let runs = (0..s.session.instances().len()).find_map(|i| {
                loom_runtime::access::row_ranges(s.session, s.layout, i as u32).unwrap()
            }).unwrap();
            let parts = runs.iter().map(|r| (r.start, r.end, r.range.clone())).collect::<Vec<_>>();
            assert_eq!(parts, [(0, 5, 0..=5), (7, 7, 7..=7)]);
            for (index, names) in [(0, vec!["Move Later"]), (1, vec!["Move Earlier", "Move Later"]), (5, vec!["Move Earlier"]), (7, vec![])] {
                let row = s.session.instances().iter().position(|item| item.row_index == Some(index)).unwrap();
                let offered = loom_runtime::access::offered_actions(s.session, s.layout, row as u32).unwrap();
                assert_eq!(offered.into_iter().map(|action| action.name).collect::<Vec<_>>(), names);
            }
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn pressing_another_row_after_typing_keeps_the_draft_through_the_drop() {
        use Input::{Bool, Int, List, Null, Text};
        install_field_host();
        let id = test_page(r#"state draft = ""
            state log = ""
            VStack(spacing: 0) {
                TextField("Name", text: $draft).frame(width: 200, height: 40)
                for n in [0, 1] key n {
                    Rect().frame(width: 200, height: 30).onTap { log += "tap" }.onMenu { log += "menu" }
                }.onMove { log += draft }
            }"#);
        let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        let send = |y: i64, event: &[Input<'_>]| hosted_input(id, &surface, 100., y as f64, &[List(event)]).unwrap()[4];
        let down = |y| {
            send(y, &[Int(0), Int(100), Int(y), Int(1)]);
            send(y, &[Int(16), Null, Int(100), Int(y), Int(1), Bool(false)]);
        };
        let up = |y| send(y, &[Int(1), Int(100), Int(y), Null, Bool(false)]);
        down(20);
        up(20);
        send(20, &[Int(12), Text("Ada")]);
        assert_eq!(field_state(id).0, "Ada");
        down(55);
        assert_eq!(field_state(id).2, Some((3..3, None)));
        let drag = || crate::page::queries::query(id, &[Text("editing"), Text("drag")]).unwrap()[12];
        assert_eq!(drag(), 0);
        send(85, &[Int(6), Int(100), Int(85), Int(3)]);
        assert_eq!(row_motion(id), (true, Some(1)));
        assert_eq!(drag(), 0);
        send(85, &[Int(16), Int(-1)]);
        assert!(field_state(id).2.is_none());
        up(85);
        let mut landed = surface;
        landed[2] = Int(1);
        requested(id, &[Text("render"), List(&landed), List(&[])]);
        let (draft, _, field) = field_state(id);
        assert_eq!(draft, "Ada");
        assert_eq!(slot(id, 1), "Ada");
        assert!(field.is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn a_right_click_names_the_segment_below_it() {
        use Input::{Int, List, Null};
        let id = hosted(r#"state log = ""
            VStack(spacing: 0) {
                Segments(titles: ["A", "B", "C"], selected: 0).frame(width: 180, height: 20).onMenu { log += segment }
                Rect().frame(width: 180, height: 20).onMenu { log += segment }
            }"#);
        let surface = [Int(180), Int(40), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        for (x, y) in [(20, 10), (90, 10), (160, 10), (90, 30)] {
            hosted_input(id, &surface, x as f64, y as f64, &[List(&[Int(15), Int(x), Int(y)])]).unwrap();
        }
        assert_eq!(slot(id, 0), "012-1");
        assert!(crate::free(id));
    }

    #[test]
    fn a_finger_waits_for_a_movable_row_but_leaves_its_slider_and_fixed_neighbor_alone() {
        use loom_runtime::controls::gesture::Reach;
        let id = open(r#"VStack(spacing: 0) {
            for n in [0, 1] key n {
                HStack(spacing: 0) {
                    Rect().frame(width: 100, height: 50)
                    Slider(0.5).frame(width: 100, height: 50).onChange { }
                }.moveDisabled(n == 1)
            }.onMove { }
            Rect().frame(width: 200, height: 50).onDrag { }.onMenu { }
        }"#);
        let reach = |x, y| crate::window_finger(id, Point { x, y }, false).unwrap();
        assert_eq!(reach(150., 25.), Reach::Immediate);
        assert_eq!(reach(50., 75.), Reach::Scroll);
        assert_eq!(reach(50., 125.), Reach::AfterHold);
        assert_eq!(reach(50., 25.), Reach::AfterHold);
        let handle = find::<PageHandle>(id).unwrap();
        let keeps = |x, y| handle.lock().unwrap().as_mut().unwrap().page.row_keeps_focus(Point { x, y }).unwrap();
        assert!(keeps(50., 25.));
        assert!(!keeps(150., 25.));
        assert!(!keeps(50., 75.));
        assert!(crate::free(id));
    }

    fn row_motion(id: u64) -> (bool, Option<usize>) {
        let answer = crate::page::motion(id);
        assert_eq!(answer.state, crate::DONE);
        let bytes = find::<Vec<u8>>(answer.id).unwrap();
        assert!(crate::free(answer.id));
        let lifted = bytes[17..].ends_with(&(u32::MAX - 4).to_le_bytes());
        let hole = crate::page::queries::query(id, &[Input::Text("rowHole")])
            .filter(|record| !record.is_empty())
            .map(|record| count(&mut &record[..]));
        assert_eq!(lifted, hole.is_some());
        (bytes[0] & 32 != 0, hole)
    }

    #[test]
    fn a_held_move_over_a_row_keeps_its_drop_position() {
        use Input::Int;
        let id = open(r#"VStack(spacing: 0) {
            for n in [0, 1, 2] key n { Rect().frame(width: 200, height: 30) }.onMove {}
        }"#);
        asked(id, &[Int(0), Int(100), Int(15), Int(1)]);
        assert_eq!(row_motion(id), (true, None));
        asked(id, &[Int(6), Int(100), Int(75), Int(3)]);
        assert_eq!(row_motion(id), (true, Some(2)));
        asked(id, &[Int(7)]);
        assert_eq!(row_motion(id), (false, None));
        assert!(crate::free(id));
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
                let surface = [200, 100, 0, 1, 1, 12, 1, 1].map(Int);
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
                assert_eq!(s.access.iter().map(|row| row.on).collect::<Vec<_>>(), [Some(n == 1)]);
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

    pub(crate) fn install_field_host() {
        use loom_runtime::controls::field_geometry::Placement;
        const AREA: Frame = Frame { x: 10., y: 10., width: 100., height: 28. };
        fn single_line_rows(input: FieldRows<'_>) -> Rows {
            use loom_runtime::controls::typing::Row;
            let Some((_, field)) = input.layout.focused_field() else { return Rows::default() };
            if input.other.is_some() || field.edit.multiline {
                return Rows::default();
            }
            let row = Row { units: 0..field.edit.length(), ..Default::default() };
            Rows { rows: vec![row], ..Default::default() }
        }
        set_dictionary(|text| if text == "我们明天去北京" { vec![0, 2, 4, 5, 7] } else { vec![] });
        set_typing_host(TypingHost {
            clusters: character_ends,
            rows: single_line_rows,
            speech: |_, _, _| None,
            spot: |_, point, _| {
                Some(Caret {
                    index: (point.x / 10.) as usize,
                    upstream: false,
                })
            },
            room: |layout| {
                let view = layout.focused_field()?.1.hold.view.unwrap_or_default();
                let placement = Placement { area: AREA, clip: AREA, left: 10., top: 16., hang: 0., text_width: 158., overflow: 0. };
                Some(FieldRoom { view, asked: Some(view), placement })
            },
        });
    }

    pub(crate) fn press_word(id: u64) {
        use loom_runtime::controls::{caret_places::{CaretPlaces, Letter}, typing::Row};
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Select([0, 5]));
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let area = Frame { x: 0., y: 0., width: 200., height: 50. };
        let letters = [Letter { start: 0, end: 5, leading: 0., trailing: 50., rtl: false }];
        let row = Row { units: 0..5, height: 50., places: CaretPlaces::new(&letters, false, false), ..Row::default() };
        let press = Press { point: Point { x: 10., y: 25. }, clicks: 1, extends: false };
        let field = live.page.typing().unwrap();
        assert!(field.hold_selection(press, 1, &Rows { rows: vec![row], area }));
    }

    #[test]
    fn a_drag_can_remove_only_the_original_word_once() {
        use Input::{Null, Text};
        install_field_host();
        for changed in [false, true] {
            let id = open(r#"
                state word = "alpha beta"
                TextField("Word", text: $word).frame(width: 200, height: 50)
            "#);
            press_word(id);
            let handle = find::<PageHandle>(id).unwrap();
            let ask = |action| super::super::queries::query(id, &[Text("editing"), Text("drag"), action]);
            {
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                super::track_editor(live);
                assert!(live.page.typing().unwrap().lift_text(Point { x: -40., y: -40. }));
            }
            let offer = ask(Null).unwrap();
            let mut bytes = offer.as_slice();
            assert_eq!((count(&mut bytes), count(&mut bytes), text(&mut bytes)), (0, 5, "alpha".to_string()));
            if changed { type_field(id, Typed::Text("omega")); }
            let range = ask(Text("remove"));
            if changed {
                assert!(range.is_none());
            } else {
                let range = range.unwrap();
                let mut bytes = range.as_slice();
                assert_eq!((count(&mut bytes), count(&mut bytes)), (0, 5));
            }
            assert!(ask(Text("remove")).is_none());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn an_outgoing_word_is_offered_once_and_withdrawn_on_cancellation() {
        use Input::{Int, List};
        let id = open(r#"
            state hidden = false
            state word = "alpha beta"
            TextField("Word", text: $word).secure(hidden).frame(width: 200, height: 50)
        "#);
        press_word(id);
        let send = |events: &[Input<'_>]| {
            let surface = [200, 100, 1, 1, 1, 0, 1, 1].map(Int);
            let packet = [List(&surface), List(&[]), List(&[Int(0); 3]), List(events)];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            let mut data = &bytes.strip_prefix(b"LPU1").unwrap()[1..];
            let looks = count(&mut data);
            data = &data[5 * looks..];
            assert!(crate::free(answer.id));
            data.strip_prefix(&[3]).map(|mut offer| text(&mut offer))
        };
        let check_field = |active| {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let reply = field(live, &[Input::Text("drag")]).unwrap();
            assert_eq!(reply[4], u8::from(active));
            assert_eq!(&reply[5..], &field(live, &[]).unwrap()[4..]);
        };
        install_field_host();
        let moved = |x| [Int(6), Int(x), Int(25), Int(3)];
        assert_eq!(send(&[List(&moved(12))]), None);
        assert_eq!(send(&[List(&moved(13))]).as_deref(), Some("alpha"));
        check_field(true);
        assert_eq!(send(&[List(&moved(15))]), None);
        assert_eq!(send(&[List(&[Int(7)])]).as_deref(), Some(""));
        check_field(false);
        press_word(id);
        assert_eq!(send(&[List(&moved(20)), List(&[Int(7)])]), None);
        press_word(id);
        assert_eq!(send(&[List(&moved(20))]).as_deref(), Some("alpha"));
        update_first_slot(id, Input::Bool(true));
        assert_eq!(send(&[List(&moved(21))]).as_deref(), Some(""));
        assert_eq!(send(&[List(&moved(22))]), None);
        assert!(crate::free(id));
    }

    #[test]
    fn a_replaced_selection_cannot_land_in_another_field() {
        let id = open(r#"
            state first = "alpha beta"
            state second = ""
            VStack(spacing: 0) {
                TextField("First", text: $first).frame(width: 200, height: 50)
                TextField("Second", text: $second).frame(width: 200, height: 50)
            }
        "#);
        press_word(id);
        let point = Point { x: 10., y: 75. };
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            assert!(live.page.typing().unwrap().lift_text(point));
        }
        update_first_slot(id, Input::Text("another line"));
        type_field(id, Typed::Drop { point, offset: None, flags: 0 });
        crate::with_page_snapshot(id, |s| {
            let values = s.session.values();
            assert_eq!(values.text(s.session.state()[0]).unwrap(), "another line");
            assert_eq!(values.text(s.session.state()[1]).unwrap(), "");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn dragging_a_word_to_another_field_copies_it_and_transfers_focus() {
        use loom_runtime::controls::keyboard::COMMAND;
        let id = open(r#"
            state first = "alpha beta"
            state second = ""
            VStack(spacing: 0) {
                TextField("First", text: $first).frame(width: 200, height: 50)
                TextField("Second", text: $second).limit(3).frame(width: 200, height: 50)
            }
        "#);
        press_word(id);
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let field = live.page.typing().unwrap();
            let point = Point { x: 10., y: 75. };
            assert!(field.lift_text(point));
            let release = Control::Release { point, window_local: None, cancelled: true };
            follow_press(live, &release, live.surface, 0).unwrap();
        }
        let check = |text: &str| {
            crate::with_page_snapshot(id, |s| {
                let values = s.session.values();
                assert_eq!(values.text(s.session.state()[0]).unwrap(), "alpha beta");
                assert_eq!(values.text(s.session.state()[1]).unwrap(), text);
                let edit = &s.layout.focused_field().unwrap().1.edit;
                assert_eq!(edit.text(), text);
                assert_eq!(edit.selection(), 0..text.len());
            }).unwrap();
        };
        check("alp");
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
        check("");
        assert!(crate::free(id));
    }

    #[test]
    fn a_dragged_text_lands_in_the_middle_of_another_field_and_a_limit_cuts_its_end() {
        use loom_runtime::controls::{caret_places::{CaretPlaces, Letter}, keyboard::COMMAND, typing::Row};
        for (limit, landed) in [("", "abc two def"), (".limit(9)", "abc two d")] {
            let id = open(&format!(r#"
                state note = "one two three"
                state other = "abc def"
                VStack(spacing: 0) {{
                    TextField("Note", text: $note).frame(width: 200, height: 50)
                    TextField("Other", text: $other){limit}.frame(width: 200, height: 50)
                }}
            "#));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Select([4, 8]));
            {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                let area = Frame { x: 0., y: 0., width: 200., height: 50. };
                let letters = [Letter { start: 4, end: 8, leading: 40., trailing: 80., rtl: false }];
                let row = Row { units: 4..8, height: 50., places: CaretPlaces::new(&letters, false, false), ..Row::default() };
                let press = Press { point: Point { x: 50., y: 25. }, clicks: 1, extends: false };
                let field = live.page.typing().unwrap();
                assert!(field.hold_selection(press, 5, &Rows { rows: vec![row], area }));
                let point = Point { x: 40., y: 75. };
                assert!(field.lift_text(point));
                let surface = live.surface;
                live.page.drop_field(point, 0, &field_rules(None), SYSTEM, surface, &mut live.metrics, |_, _| Some(4)).unwrap();
            }
            type_field(id, Typed::Drop { point: Point { x: 40., y: 75. }, offset: None, flags: 0 });
            let check = |other: &str, selected: &str| crate::with_page_snapshot(id, |s| {
                let edit = &s.layout.focused_field().unwrap().1.edit;
                assert_eq!((edit.text(), edit.selected()), (other, selected), "{limit}");
                assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "one two three", "{limit}");
            }).unwrap();
            check(landed, "two ");
            type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
            check("abc def", "");
            assert!(crate::free(id));
        }
    }

    fn ask_editor(id: u64, question: &str) -> Option<Vec<u8>> {
        let editor = super::super::queries::query(id, &[Input::Text("editing")])?;
        let [lease, field] = [&editor[..8], &editor[12..20]].map(|part| Input::Int(i64::from_le_bytes(part.try_into().unwrap())));
        super::super::queries::query(id, &[Input::Text("editing"), Input::List(&[Input::Int(id as i64), field, lease]), Input::Text(question)])
    }

    fn drop_text(id: u64, text: &str, x: f64, y: f64) -> bool {
        asked(id, &[Input::Int(13), Input::Text(text), Input::Double(x), Input::Double(y)])[4] & 1 != 0
    }

    fn edited(id: u64) -> Option<(String, std::ops::Range<usize>)> {
        crate::with_page_snapshot(id, |s| s.layout.focused_field().map(|(_, field)| (field.edit.text().to_owned(), field.edit.selection()))).unwrap()
    }

    #[test]
    fn a_secret_text_is_gone_when_its_field_turns_open() {
        install_field_host();
        for leaves in [false, true] {
            let id = open("state hidden = true\nVStack { TextField(\"Word\").secretField(hidden ? \"key\" : \"\").id(\"entry\"); TextField(\"Other\") }");
            let secret = || crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text("key")]).map(|data| text(&mut &data[..]));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Text("hush"));
            assert_eq!(secret().as_deref(), Some("hush"));
            if leaves { type_field(id, Typed::Focus(Some(1), None)); }
            update_first_slot(id, Input::Bool(false));
            for focuses in [false, true] {
                if focuses { type_field(id, Typed::Focus(Some(0), None)); }
                let told = crate::with_page_snapshot(id, |s| s.layout.content(s.session, 1).unwrap().0).unwrap();
                assert_eq!((told.as_str(), secret()), ("", None), "{leaves} {focuses}");
            }
            for flags in [loom_runtime::controls::keyboard::COMMAND, loom_runtime::controls::keyboard::COMMAND | loom_runtime::controls::keyboard::SHIFT] {
                type_field(id, Typed::Key { code: 6, letter: Some("z"), flags });
                let told = crate::with_page_snapshot(id, |s| s.layout.content(s.session, 1).unwrap().0).unwrap();
                assert_eq!(told, "", "{leaves} undo {flags}");
            }
            assert!(crate::free(id));
        }
    }

    fn emitted(answer: &[u8]) -> bool {
        answer.windows(5).any(|word| word == b"heard")
    }

    #[test]
    fn the_buttons_of_a_search_tell_its_document() {
        install_field_host();
        for (options, focused) in [("", true), ("", false), (".loading(true)", true)] {
            let id = open(&format!("SearchField(\"Find\").onChange {{ emit(\"heard\", newValue) }}{options}.frame(width: 200, height: 30)"));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Text("cat"));
            if !focused { type_field(id, Typed::Focus(None, None)); }
            let point = [Input::Double(190.), Input::Double(50.)];
            requested(id, &[Input::Text("render"), Input::List(&[200, 100, 1, 1, 1, 0, 1, 1].map(Input::Int)), Input::List(&[])]);
            asked(id, &[Input::Int(0), point[0], point[1], Input::Int(1)]);
            let surface = [200, 100, 2, 1, 1, 0, 1, 1].map(Input::Int);
            let release = [Input::Int(1), point[0], point[1], Input::Null, Input::Bool(false)];
            let answer = hosted_input(id, &surface, 190., 50., &[Input::List(&release)]).unwrap();
            assert!(emitted(&answer), "{options} {focused}");
            assert_eq!(edited(id).map(|field| field.0).unwrap_or_default(), "", "{options} {focused}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn text_from_outside_lands_where_it_is_dropped_and_goes_with_one_undo() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        let id = open(r#"
            state first = "alpha beta"
            state second = "two"
            VStack(spacing: 0) {
                TextField("First", text: $first).frame(width: 200, height: 40)
                TextField("Second", text: $second).limit(6).frame(width: 200, height: 30)
                SearchField("Find").frame(width: 200, height: 30)
            }
        "#);
        let state = |at: usize| crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[at]).unwrap().to_owned()).unwrap();
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Select([0, 5]));
        assert!(drop_text(id, "new ", 60., 20.));
        assert_eq!((state(0).as_str(), edited(id)), ("alpha new beta", Some(("alpha new beta".into(), 6..10))));
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
        assert_eq!((state(0).as_str(), edited(id)), ("alpha beta", Some(("alpha beta".into(), 0..5))));
        assert!(drop_text(id, "wxyz", 30., 55.));
        assert_eq!((state(0).as_str(), state(1).as_str(), edited(id)), ("alpha beta", "twowxy", Some(("twowxy".into(), 3..6))));
        assert!(drop_text(id, "a\nb", 0., 85.));
        assert_eq!(edited(id), Some(("a b".into(), 0..3)));
        assert!(!drop_text(id, "", 0., 20.));
        assert!(drop_text(id, "more", 0., 55.));
        assert_eq!((state(1).as_str(), edited(id)), ("moretw", Some(("moretw".into(), 0..4))));
        assert!(crate::free(id));
    }

    #[test]
    fn text_from_another_program_lands_in_every_kind_of_field_as_one_undo_step() {
        use loom_runtime::controls::{keyboard::COMMAND, typing::InputTarget};
        install_field_host();
        let page = |body: &str| hosted(&format!("state note = \"one two three\"\nstate other = \"abc def\"\nstate code = \"\"\nVStack {{ {body} }}"));
        let middle = |id, name: &str| {
            let at = super::super::queries::query(id, &[Input::Text("frame"), Input::Text(name)]).unwrap();
            let [y, height] = [1, 3].map(|side| f64::from_le_bytes(at[side * 8..(side + 1) * 8].try_into().unwrap()));
            y + height / 2.
        };
        let depth = |id| find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.typing().unwrap().editor.edit.undo_depth();
        for (kind, dropped, expected, selected) in [
            (r#"TextField("Note", text: $note)"#, "big ", "one big two three", "big "),
            (r#"TextField("Note", text: $note).lineLimit(4)"#, "a\nb ", "one a\nb two three", "a\nb "),
            (r#"SearchField("Find", text: $note)"#, "a\nb ", "one a b two three", "a b "),
        ] {
            let id = page(&format!(r#"{kind}.id("note").fillWidth()"#));
            type_field(id, Typed::Find(InputTarget::Name("note"), Found::Caret));
            assert!(drop_text(id, dropped, 40., middle(id, "note")), "{kind}");
            let (text, selection) = edited(id).unwrap();
            let units: Vec<_> = text.encode_utf16().collect();
            assert_eq!((text.as_str(), String::from_utf16(&units[selection]).unwrap().as_str()), (expected, selected), "{kind}");
            assert_eq!(depth(id), 1, "{kind}");
            type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
            assert_eq!(edited(id).unwrap().0, "one two three", "{kind}");
            assert!(crate::free(id));
        }
        for options in [".secure()", ".disabled(true)", r#".allow("[a-c]")"#] {
            let id = page(&format!(r#"TextField("Note", text: $note).id("note").fillWidth(); TextField("Other", text: $other){options}.id("other").fillWidth()"#));
            type_field(id, Typed::Find(InputTarget::Name("note"), Found::Caret));
            assert!(!drop_text(id, "xyz", 40., middle(id, "other")), "{options}");
            assert_eq!(edited(id).unwrap().0, "one two three", "{options}");
            assert_eq!(slot_text(id, 1), "abc def", "{options}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_field_locked_after_focus_rejects_edits_without_locking_its_sibling() {
        use loom_runtime::controls::typing::InputTarget;
        install_field_host();
        let id = open(r#"
            state locked = false
            state first = "Ada"
            state last = "Lee"
            VStack {
                TextField("First", text: $first).id("first").disabled(locked)
                TextField("Last", text: $last).id("last")
            }
        "#);
        let focus = |name| type_field(id, Typed::Find(InputTarget::Name(name), Found::Caret));
        assert_ne!(focus("first") & 1, 0);
        update_first_slot(id, Input::Bool(true));
        type_field(id, Typed::Text("1"));
        type_field(id, Typed::Paste("2"));
        assert_eq!(focus("first") & 1, 0);
        assert_eq!(slot_text(id, 1), "Ada");
        assert_ne!(focus("last") & 1, 0);
        type_field(id, Typed::Text("3"));
        assert!(slot_text(id, 2).contains('3'));
        update_first_slot(id, Input::Bool(false));
        assert_ne!(focus("first") & 1, 0);
        type_field(id, Typed::Text("4"));
        assert!(slot_text(id, 1).contains('4'));
        assert!(crate::free(id));
    }

    #[test]
    fn text_from_outside_never_lands_in_a_secret_or_disabled_field_or_beside_one() {
        install_field_host();
        let id = open(r#"
            state open = "open"
            VStack(spacing: 0) {
                TextField("Open", text: $open).frame(width: 200, height: 20)
                TextField("Hidden").id("hidden").secure().frame(width: 200, height: 20)
                TextField("Kept").secretField("kept").frame(width: 200, height: 20)
                TextField("Off").id("off").disabled(true).frame(width: 200, height: 20)
                Rect().frame(width: 200, height: 20)
            }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        for y in [30., 50., 70., 90.] {
            assert!(!drop_text(id, "text", 0., y), "{y}");
            assert_eq!(edited(id).unwrap().0, "open", "{y}");
        }
        assert!(drop_text(id, "text", 0., 10.));
        assert_eq!(edited(id).unwrap().0, "textopen");
        assert!(crate::free(id));
    }

    #[test]
    fn text_from_outside_fills_a_token_field_and_is_refused_by_allow() {
        use loom_runtime::controls::keyboard::COMMAND;
        install_field_host();
        let id = open(&format!("state note = \"one two three\"\nVStack(spacing: 0) {{ TokenField(\"To\", text: $note, tokens: []).frame(width: 200, height: 40); Rect().frame(width: 200, height: 60) }}"));
        let dropped = "big ";
        assert!(drop_text(id, dropped, 40., 20.));
        let whole = format!("one {dropped}two three");
        assert_eq!(slot_text(id, 0), whole);
        assert_eq!(edited(id), Some((whole, 4..4 + dropped.len())));
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
        assert_eq!(slot_text(id, 0), "one two three");
        assert!(crate::free(id));
        let id = open("state other = \"abc def\"\nVStack(spacing: 0) { TextField(\"Other\", text: $other).allow(\"[a-c]\").frame(width: 200, height: 40); Rect().frame(width: 200, height: 60) }");
        assert!(!drop_text(id, "xyz", 40., 20.));
        assert_eq!(slot_text(id, 0), "abc def");
        assert!(crate::free(id));
    }

    fn slot_text(id: u64, slot: usize) -> String {
        crate::with_page_snapshot(id, |s| {
            s.session
                .values()
                .text(s.session.state()[slot])
                .unwrap()
                .to_owned()
        })
        .unwrap()
    }

    #[test]
    fn leaving_a_field_keeps_its_composition_and_tells_it_once() {
        install_field_host();
        for next in [None, Some(1)] {
            let id = open(
                r#"
                state name = "a"
                state told = ""
                VStack(spacing: 0) {
                    TextField("Name", text: $name).limit(2).frame(width: 200, height: 40).onChange { told = told + "[" + name + "]" }
                    TextField("Next").frame(width: 200, height: 40)
                }
            "#,
            );
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Select([1, 1]));
            type_field(
                id,
                Typed::Marked {
                    text: "界!",
                    start: 2,
                    end: 2,
                },
            );
            assert_eq!(
                (edited(id).unwrap().0.as_str(), slot_text(id, 1).as_str()),
                ("a界!", "")
            );
            type_field(id, Typed::Focus(next, None));
            assert_eq!(
                (slot_text(id, 0).as_str(), slot_text(id, 1).as_str()),
                ("a界", "[a界]"),
                "{next:?}"
            );
            assert_eq!(edited(id).map(|field| field.0), next.map(|_| String::new()));
            type_field(id, Typed::Unmark);
            assert_eq!(slot_text(id, 1), "[a界]");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_menu_closes_when_its_field_is_taken_from_the_page() {
        install_field_host();
        let id = open("state shown = true\nVStack(spacing: 0) { if shown { TextField(\"Name\").frame(width: 200, height: 25) }\nSpacer() }");
        type_field(id, Typed::Focus(Some(0), None));
        show_menu(id);
        assert!(is_open(id));
        update_first_slot(id, Input::Bool(false));
        tell_menu(id, &[Input::Int(2), Input::Double(40.), Input::Double(20.), Input::Null, Input::Bool(false)]);
        assert!(!is_open(id));
        assert!(crate::free(id));
    }

    #[test]
    fn a_menu_of_a_field_does_nothing_when_the_field_is_gone() {
        use loom_runtime::controls::keyboard::COMMAND;

        install_field_host();
        let id = open("state shown = true\nVStack(spacing: 0) { if shown { TextField(\"Name\").frame(width: 200, height: 25) }\nTextField(\"Other\").id(\"other\").frame(width: 200, height: 25) }");
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("word"));
        type_field(id, Typed::Select([0, 4]));
        show_menu(id);
        let (copy, works) = menu_row(id, "Copy").unwrap();
        assert!(works);
        update_first_slot(id, Input::Bool(false));
        tell_menu(id, &[Input::Int(2), Input::Double(40.), Input::Double(20.), Input::Null, Input::Bool(false)]);
        assert!(!is_open(id));
        type_field(id, Typed::Find(loom_runtime::controls::typing::InputTarget::Name("other"), Found::Caret));
        type_field(id, Typed::Text("next"));
        type_field(id, Typed::Select([0, 4]));
        assert_eq!((press_at(id, copy), release_at(id, copy)), (None, None));
        assert_eq!(edited(id), Some(("next".into(), 0..4)));
        let copied = type_reply(id, Typed::Key { code: code("c").unwrap_or(0), letter: Some("c"), flags: COMMAND });
        assert!(copied.windows(4).any(|word| word == b"next"));
        assert!(crate::free(id));
    }

    #[test]
    fn a_composition_longer_than_the_limit_is_shown_as_it_is_typed() {
        install_field_host();
        let id = hosted(
            r#"
            state sign = ""
            state told = ""
            state other = ""
            TextField("Sign", text: $sign).limit(2).frame(width: 200, height: 40).onChange { told = told + "[" + sign + "]" }
        "#,
        );
        let shown = || {
            let marked = crate::with_page_snapshot(id, |s| s.layout.active_field(0).unwrap().edit.marked()).unwrap();
            (edited(id).unwrap(), marked, slot_text(id, 0))
        };
        type_field(id, Typed::Focus(Some(0), None));
        for (text, kept) in [("z", "z"), ("zh", "zh"), ("zha", "zh"), ("zhan", "zh"), ("zhang", "zh")] {
            let end = text.len();
            type_field(id, Typed::Marked { text, start: end, end });
            let expected = ((text.to_owned(), end..end), Some(0..end), kept.to_owned());
            assert_eq!(shown(), expected);
            write_state(id, 2, Input::Text(text));
            assert_eq!(shown(), expected, "the next frame");
        }
        type_field(id, Typed::Text("张"));
        assert_eq!(shown(), (("张".into(), 1..1), None, "张".into()));
        assert_eq!(slot_text(id, 1), "[z][zh][张]");
        assert!(crate::free(id));
    }

    #[test]
    fn a_change_from_outside_takes_the_place_of_a_composition() {
        install_field_host();
        let id = hosted(
            r#"
            state name = "ab"
            state told = ""
            TextField("Name", text: $name).frame(width: 200, height: 40).onChange { told = told + "[" + name + "]" }
        "#,
        );
        let marked = || {
            crate::with_page_snapshot(id, |s| s.layout.active_field(0).unwrap().edit.marked())
                .unwrap()
        };
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Select([1, 1]));
        type_field(
            id,
            Typed::Marked {
                text: "ni",
                start: 2,
                end: 2,
            },
        );
        assert_eq!(
            (edited(id), marked()),
            (Some(("anib".into(), 3..3)), Some(1..3))
        );
        write_state(id, 0, Input::Text("new"));
        assert_eq!((edited(id), marked()), (Some(("new".into(), 3..3)), None));
        type_field(id, Typed::Unmark);
        assert_eq!(
            (slot_text(id, 0).as_str(), slot_text(id, 1).as_str()),
            ("new", "[anib]")
        );
        type_field(id, Typed::Text("!"));
        assert_eq!(
            (slot_text(id, 0).as_str(), slot_text(id, 1).as_str()),
            ("new!", "[anib][new!]")
        );
        assert!(crate::free(id));
    }

    #[test]
    fn a_composition_the_page_refuses_leaves_the_field_when_it_ends() {
        install_field_host();
        for end in [Typed::Unmark, Typed::Text("ㅁ"), Typed::Text("ㅠ")] {
            let id = hosted(
                r#"
                state number = "12"
                TextField("Number", text: $number).frame(width: 200, height: 40).onChange {
                    number = replace(replace(number, "ㅁ", ""), "ㅠ", "")
                }
            "#,
            );
            let shown = || {
                crate::page::queries::query(id, &[Input::Text("editing")]).unwrap();
                let marked = crate::with_page_snapshot(id, |s| s.layout.active_field(0).unwrap().edit.marked()).unwrap();
                (edited(id).unwrap(), marked, slot_text(id, 0))
            };
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Marked { text: "ㅁ", start: 1, end: 1 });
            assert_eq!(shown(), (("12ㅁ".into(), 3..3), Some(2..3), "12".into()));
            type_field(id, end);
            assert_eq!(shown(), (("12".into(), 2..2), None, "12".into()), "{end:?}");
            type_field(id, Typed::Text("3"));
            assert_eq!(shown(), (("123".into(), 3..3), None, "123".into()), "{end:?}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn every_commit_of_an_input_method_reaches_the_handler_at_once() {
        install_field_host();
        let id = hosted(
            r#"
            state name = ""
            state told = ""
            TextField("Name", text: $name).frame(width: 200, height: 40).onChange { told = told + "[" + name + "]"; name = "x" }
        "#,
        );
        type_field(id, Typed::Focus(Some(0), None));
        for (text, told) in [("日", "[日]"), ("本", "[日][x本]"), ("!", "[日][x本][x!]")] {
            type_field(id, Typed::Text(text));
            assert_eq!(
                (slot_text(id, 0).as_str(), slot_text(id, 1).as_str()),
                ("x", told)
            );
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_code_tells_each_digit_and_each_deletion_once() {
        let id = open(
            "state code = \"1234\"
            VStack(spacing: 0, alignment: .leading) {
                CodeField(count: 4, code: $code).frame(width: 200, height: 40).onChange { }
            }",
        );
        let send = |event: &[Input<'_>]| told_things(&asked(id, event));
        let typed = |text| send(&[Input::Int(12), Input::Text(text)]);
        let press = |code| send(&[Input::Int(11), Input::Int(code), Input::Null, Input::Int(0)]);
        send(&[Input::Int(16), Input::Int(0)]);
        assert_eq!((press(123), press(123)), (String::new(), String::new()));
        assert_eq!(typed("٩"), "0 3 code=1934 kind=type");
        assert_eq!(press(51), "0 3 code=194 kind=delete");
        assert_eq!(typed("7"), "0 3 code=174 kind=type");
        assert_eq!(typed("5"), "0 3 code=1754 kind=type");
        type_field(
            id,
            Typed::Replace {
                range: [0, 1],
                text: "",
                marked: None,
            },
        );
        assert_eq!(slot_text(id, 0), "1754");
        assert!(crate::free(id));
    }

    #[test]
    fn deleting_text_around_the_caret_leaves_the_tokens_alone() {
        let id = token_field(3, "ab", "");
        let erase = |range| {
            type_field(
                id,
                Typed::Replace {
                    range,
                    text: "",
                    marked: None,
                },
            );
        };
        send_to_field(id, &[Input::Int(5), Input::Bool(true)]);
        type_field(id, Typed::Select([2, 2]));
        erase([0, 2]);
        assert_eq!(
            field_state(id),
            ("change , ".into(), "".into(), Some((0..0, None)))
        );
        send_to_field(id, &[Input::Int(12), Input::Text("ab")]);
        type_field(id, Typed::Select([1, 1]));
        erase([1, 2]);
        erase([0, 1]);
        let told = "change , change ab, change a, change , ";
        assert_eq!(
            field_state(id),
            (told.into(), "".into(), Some((0..0, None)))
        );
        erase([0, 0]);
        assert_eq!(
            field_state(id),
            (told.into(), "".into(), Some((0..0, None)))
        );
        press_in_field(id, "left", 0);
        assert_eq!(field_state(id).2, Some((0..0, Some(3))));
        press_in_field(id, "backspace", 0);
        assert_eq!(field_state(id).0, format!("{told}remove 3, "));
        assert!(crate::free(id));
    }

    #[test]
    fn a_key_entry_hears_only_the_finished_text_of_an_input_method() {
        let id = open(
            "KeyEntry(text: \"12.5\", selection: [1, 3]).frame(width: 100, height: 20).onChange { }",
        );
        let send = |event: &[Input<'_>]| told_things(&asked(id, event));
        send(&[Input::Int(16), Input::Int(0)]);
        for draft in ["7", "78"] {
            let end = Input::Int(draft.len() as i64);
            assert_eq!(send(&[Input::Int(14), Input::Text(draft), end, end]), "");
        }
        assert_eq!(
            send(&[Input::Int(12), Input::Text("78")]),
            "0 0 kind=insert text=78"
        );
        assert_eq!(send(&[Input::Int(12), Input::Text("")]), "");
        assert_eq!(
            send(&[
                Input::Int(14),
                Input::Text("9"),
                Input::Int(0),
                Input::Int(2),
                Input::Int(1),
                Input::Int(1)
            ]),
            ""
        );
        assert_eq!(
            send(&[Input::Int(16), Input::Int(-1)]),
            "0 2 kind=focus focused=false"
        );
        assert_eq!(send(&[Input::Int(12), Input::Text("9")]), "");
        assert!(crate::free(id));
    }

    #[test]
    fn a_code_composes_nothing_and_a_locked_code_takes_nothing() {
        install_field_host();
        let id = open(
            r#"
            state code = "12"
            state locked = false
            state told = ""
            CodeField(count: 4, code: $code).disabled(locked).frame(width: 200, height: 40)
                .onChange { told = told + newValue.kind + " " + code + ", " }.onTap { told = told + "sent " + code }
        "#,
        );
        let compose = || {
            type_field(
                id,
                Typed::Marked {
                    text: "34",
                    start: 2,
                    end: 2,
                },
            );
        };
        let inputs = |id| {
            type_field(id, Typed::Text("3"));
            type_field(id, Typed::Paste("1234"));
            type_field(
                id,
                Typed::Replace {
                    range: [0, 2],
                    text: "9",
                    marked: None,
                },
            );
            type_field(
                id,
                Typed::Key {
                    code: 51,
                    letter: None,
                    flags: 0,
                },
            );
        };
        type_field(id, Typed::Focus(Some(0), None));
        compose();
        type_field(id, Typed::Focus(None, None));
        assert_eq!(
            (slot_text(id, 0).as_str(), slot_text(id, 2).as_str()),
            ("12", "")
        );
        type_field(id, Typed::Focus(Some(0), None));
        write_state(id, 1, Input::Bool(true));
        compose();
        inputs(id);
        assert_eq!(
            (slot_text(id, 0).as_str(), slot_text(id, 2).as_str()),
            ("12", "")
        );
        write_state(id, 1, Input::Bool(false));
        for digit in ["a", "٣", "4"] {
            type_field(id, Typed::Text(digit));
        }
        assert_eq!(
            (slot_text(id, 0).as_str(), slot_text(id, 2).as_str()),
            ("1234", "type 123, type 1234, sent 1234")
        );
        assert!(crate::free(id));
    }

    #[test]
    fn text_from_outside_waits_for_an_unfinished_composition() {
        install_field_host();
        let id = open("state name = \"ab\"\nTextField(\"Name\", text: $name).frame(width: 200, height: 50)");
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Marked { text: "ni", start: 2, end: 2 });
        assert!(!drop_text(id, "text", 0., 20.));
        assert_eq!(edited(id).unwrap().0, "abni");
        assert!(crate::free(id));
    }

    /// A field with "word" in it, all selected, and a view below it that counts its taps.
    fn field_under_a_menu(field: &str) -> u64 {
        install_field_host();
        let id = open(&format!(
            "state name = \"\"\nstate taps = \"\"\nVStack(spacing: 0) {{ {field}.frame(width: 200, height: 25); Rect().frame(width: 320, height: 215).onTap {{ taps += \"t\" }} }}"
        ));
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("word"));
        type_field(id, Typed::Select([0, 4]));
        id
    }

    fn tell_menu(id: u64, event: &[Input<'_>]) -> std::sync::Arc<Vec<u8>> {
        field_list_input(id, 0., 0., &[Input::List(event)]).unwrap()
    }

    fn show_menu(id: u64) {
        use Input::{Double, Int, Null};
        tell_menu(id, &[Int(30), Null, Double(40.), Double(20.), Null]);
    }

    fn menu_row(id: u64, title: &str) -> Option<(Point, bool)> {
        crate::with_page_snapshot(id, |s| {
            let menu = s.edit_menus[1]?.menu;
            let row = menu.rows.iter().find(|row| row.title == title).unwrap();
            Some((Point { x: row.frame.x + row.frame.width / 2., y: row.frame.y + row.frame.height / 2. }, row.enabled))
        }).unwrap()
    }

    fn is_open(id: u64) -> bool {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        guard.as_mut().unwrap().page.edit_menus().open().is_some()
    }

    fn command(answer: &[u8]) -> Option<u8> {
        answer.strip_prefix(b"LPM1").map(|rest| rest[0])
    }

    fn press_at(id: u64, at: Point) -> Option<u8> {
        use Input::{Double, Int};
        command(&tell_menu(id, &[Int(0), Double(at.x), Double(at.y), Int(1)]))
    }

    fn release_at(id: u64, at: Point) -> Option<u8> {
        use Input::{Bool, Double, Int, Null};
        command(&tell_menu(id, &[Int(1), Double(at.x), Double(at.y), Null, Bool(false)]))
    }

    #[test]
    fn a_row_of_the_edit_menu_is_lit_only_while_the_pointer_is_in_the_window() {
        use Input::{Bool, Double, Int, List, Null};
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        let (paste, _) = menu_row(id, "Paste").unwrap();
        let lit = || crate::with_page_snapshot(id, |s| (s.edit_menus[1].unwrap().menu.selected.is_some(), s.revision)).unwrap();
        tell_menu(id, &[Int(2), Double(paste.x), Double(paste.y), Null, Bool(false)]);
        let (is_lit, before) = lit();
        assert!(is_lit);
        field_list_input(id, 0., 0., &[List(&[Int(2)]), List(&[Int(2), Null, Double(330.), Double(20.)])]).unwrap();
        let (is_lit, after) = lit();
        assert!(!is_lit);
        assert!(after > before, "the page draws again");
        assert_eq!(press_at(id, paste), None);
        assert_eq!(release_at(id, paste), Some(4));
        assert!(crate::free(id));
    }

    #[test]
    fn a_row_of_the_edit_menu_is_chosen_by_a_press_and_a_release_and_told_once() {
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        let (paste, _) = menu_row(id, "Paste").unwrap();
        assert_eq!(press_at(id, paste), None);
        assert!(is_open(id));
        assert_eq!(release_at(id, paste), Some(4));
        assert!(!is_open(id));
        assert_eq!(release_at(id, paste), None);
        assert_eq!(field_state(id).1, "");
        assert!(crate::free(id));
    }

    #[test]
    fn the_held_button_that_opened_the_edit_menu_chooses_where_it_is_let_go() {
        use Input::{Double, Int};
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        let (copy, _) = menu_row(id, "Copy").unwrap();
        assert_eq!(release_at(id, Point { x: 40., y: 20. }), None);
        assert!(is_open(id));
        tell_menu(id, &[Int(2), Double(copy.x), Double(copy.y), Input::Null, Input::Bool(false)]);
        assert_eq!(crate::with_page_snapshot(id, |s| s.edit_menus[1].unwrap().menu.selected).unwrap(), Some(3));
        assert_eq!(release_at(id, copy), Some(3));
        assert!(crate::free(id));
    }

    #[test]
    fn a_press_outside_closes_the_edit_menu_and_reaches_no_view() {
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        let outside = Point { x: 310., y: 230. };
        press_at(id, outside);
        release_at(id, outside);
        assert!(!is_open(id));
        assert_eq!(field_state(id).1, "");
        press_at(id, outside);
        release_at(id, outside);
        assert_eq!(field_state(id).1, "t");
        show_menu(id);
        press_at(id, outside);
        assert!(!is_open(id));
        press_at(id, outside);
        release_at(id, outside);
        assert_eq!(field_state(id).1, "tt");
        assert!(crate::free(id));
    }

    #[test]
    fn the_arrows_return_and_escape_work_the_edit_menu_and_leave_the_field_alone() {
        use loom_runtime::controls::keyboard::SHIFT;
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        let key = |code, flags| command(&type_reply(id, Typed::Key { code, letter: None, flags }));
        let text = || field_state(id).0;
        show_menu(id);
        assert_eq!(key(125, 0), None);
        assert_eq!(key(36, SHIFT), None);
        assert!(is_open(id));
        assert_eq!(key(36, 0), Some(0));
        assert_eq!(text(), "word");
        show_menu(id);
        assert_eq!(key(53, 0), None);
        assert!(!is_open(id));
        show_menu(id);
        assert_eq!(command(&type_reply(id, Typed::Text("d"))), None);
        assert_eq!(key(36, 0), Some(5));
        assert_eq!(text(), "word");
        assert!(crate::free(id));
    }

    #[test]
    fn a_paste_closes_the_edit_menu_before_the_next_letter() {
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        type_field(id, Typed::Paste("Anna"));
        assert!(!is_open(id));
        type_field(id, Typed::Text("s"));
        assert_eq!(field_state(id).0, "Annas");
        assert!(crate::free(id));
    }

    #[test]
    fn a_word_marked_again_leaves_the_edit_menu_open() {
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        show_menu(id);
        type_field(id, Typed::Unmark);
        assert!(is_open(id));
        type_field(id, Typed::Replace { range: [0, 4], text: "word", marked: Some([4, 4]) });
        assert!(is_open(id));
        type_field(id, Typed::Replace { range: [0, 4], text: "words", marked: Some([5, 5]) });
        assert!(!is_open(id));
        assert_eq!(field_state(id).0, "words");
        assert!(crate::free(id));
    }

    #[test]
    fn the_open_edit_menu_keeps_letters_wheels_and_escape_from_the_page() {
        use Input::{Bool, Double, Int};
        install_field_host();
        let id = open(r#"
            state name = "word"
            state other = ""
            ScrollView { VStack(spacing: 0) { TextField("Name", text: $name).id("name").frame(width: 100, height: 30); Rect().frame(width: 100, height: 600) } }.fillWidth().fillHeight()
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        let top = || crate::scroll_places(id, loom_runtime::controls::Point { x: 50., y: 60. }).first().map_or(0., |offset| offset[1]);
        let wheel = || {
            field_list_input(id, 50., 60., &[Input::List(&[Int(3), Double(50.), Double(60.), Double(0.), Double(-40.), Int(0), Int(0), Bool(true), Int(0), Bool(false)])]).unwrap();
        };
        let escape = || {
            let answer = field_list_input(id, 0., 0., &[Input::List(&[Int(11), Input::Text("escape"), Input::Null, Int(0)])]).unwrap();
            let is_taken = answer.get(4).is_some_and(|flags| flags & 1 != 0);
            (is_taken, crate::with_page_snapshot(id, |s| s.layout.focused_field().is_some()).unwrap())
        };
        let before = top();
        tell_menu(id, &[Int(30), Input::Null, Double(160.), Double(10.), Input::Null]);
        assert!(is_open(id));
        type_field(id, Typed::Text("s"));
        assert_eq!(field_state(id).0, "word");
        assert_eq!(crate::with_page_snapshot(id, |s| s.edit_menus[1].unwrap().menu.selected.map(|row| s.edit_menus[1].unwrap().menu.rows[row].title.clone())).unwrap().as_deref(), Some("Select All"));
        wheel();
        assert_eq!(top(), before);
        assert!(is_open(id));
        assert_eq!(escape(), (true, true));
        assert!(!is_open(id));
        assert_eq!(escape(), (true, false));
        assert_eq!(escape(), (false, false));
        wheel();
        assert!(top() > before);
        assert!(crate::free(id));
    }

    #[test]
    fn the_edit_menu_closes_when_its_field_or_the_page_that_holds_it_goes() {
        use Input::{Double, Int, List, Null};
        install_field_host();
        let id = open("state shown = true\nZStack { if shown { TextField(\"Name\").frame(width: 100, height: 30) } }");
        type_field(id, Typed::Focus(Some(0), None));
        show_menu(id);
        assert!(is_open(id));
        write_state(id, 0, Input::Bool(false));
        tell_menu(id, &[Int(2), Double(5.), Double(230.), Null, Input::Bool(false)]);
        assert!(!is_open(id));
        assert!(crate::free(id));

        for key in ["return", "escape", "down"] {
            let child = field_under_a_menu("TextField(\"Name\", text: $name)");
            install_field_host();
            let root = open("Rect().frame(width: 320, height: 240)");
            tell_menu(root, &[Int(30), List(&[Int(child as i64), Null]), Double(40.), Double(20.), Null]);
            type_reply(root, Typed::Key { code: 125, letter: None, flags: 0 });
            assert!(!rows_told(root).is_empty());
            assert!(crate::free(child));
            press_in_field(root, key, 0);
            assert!(!is_open(root));
            assert_eq!(rows_told(root), []);
            assert_eq!(command(&tell_menu(root, &[Int(11), Input::Text(key), Null, Int(0)])), None);
            assert_eq!(command(&tell_menu(root, &[Int(12), Input::Text("a")])), None);
            assert!(crate::free(root));
        }
    }

    #[test]
    fn the_edit_menu_wears_the_colours_of_the_page_that_holds_its_field() {
        use Input::{Double, Int, List, Null};
        let child = field_under_a_menu("TextField(\"Name\", text: $name)");
        install_field_host();
        let root = open("Rect().frame(width: 320, height: 240)");
        let turn = |dark: i64| {
            let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8 + dark), Null, Int(1)];
            hosted_input(child, &surface, 0., 0., &[List(&[Int(2), Double(5.), Double(230.), Null, Input::Bool(false)])]).unwrap();
        };
        let card = || find::<PageHandle>(root).unwrap().lock().unwrap().as_mut().unwrap().page.edit_menus().open().unwrap().tokens.unwrap()[1];
        let own = |page: u64| find::<PageHandle>(page).unwrap().lock().unwrap().as_mut().unwrap().page.menu_tokens()[1];
        turn(1);
        let night = own(child);
        assert_ne!(night, own(root));
        tell_menu(root, &[Int(30), List(&[Int(child as i64), Null]), Double(40.), Double(20.), Null]);
        assert_eq!(card(), night);
        turn(0);
        tell_menu(root, &[Int(2), Double(5.), Double(230.), Null, Input::Bool(false)]);
        assert_eq!(card(), own(child));
        assert_ne!(card(), night);
        assert!(crate::free(child));
        assert!(crate::free(root));
    }

    #[test]
    fn a_guess_of_the_edit_menu_is_told_with_the_word_it_corrects() {
        use Input::{Double, Int, List, Null, Text};
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        tell_menu(id, &[Int(30), Null, Double(40.), Double(20.), List(&[Text("word"), Int(0), Int(4), List(&[Text("ward")])])]);
        let (guess, _) = menu_row(id, "ward").unwrap();
        press_at(id, guess);
        let answer = tell_menu(id, &[Int(1), Double(guess.x), Double(guess.y), Null, Input::Bool(false)]);
        let told = [&b"LPM1\x08"[..], &4u32.to_le_bytes(), b"ward", &[1], &4u32.to_le_bytes(), b"word", &0u32.to_le_bytes(), &4u32.to_le_bytes(), b"LPU1"].concat();
        assert!(answer.starts_with(&told), "{answer:?}");
        assert!(crate::free(id));
    }

    #[test]
    fn shown_text_has_a_menu_that_copies_it_or_its_link() {
        use Input::{Bool, Double, Int, Null};
        for (link, title, code) in [(false, "Copy", 3), (true, "Copy Link", 7)] {
            let id = field_under_a_menu("TextField(\"Name\", text: $name)");
            tell_menu(id, &[Int(30), Bool(link), Double(40.), Double(20.), Null]);
            assert_eq!(rows_told(id), [(title.to_owned(), true, false)]);
            let (at, _) = menu_row(id, title).unwrap();
            press_at(id, at);
            assert_eq!(release_at(id, at), Some(code));
            assert_eq!(rows_told(id), []);
            assert!(crate::free(id));
        }
    }

    #[test]
    fn the_menu_of_a_field_opens_towards_the_end_of_the_line_and_stays_in_the_window() {
        use Input::{Double, Int, Null};
        use loom_runtime::controls::edit_menu::EditCommand;
        for (x, right_to_left, left_edge) in [(210., false, Some(210.)), (210., true, None), (100., true, Some(100.)), (330., false, None)] {
            install_field_host();
            let id = open("ZStack { TextField(\"Name\").fillWidth().frame(height: 280) }.fillWidth()");
            let surface = [Int(420), Int(300), Int(0), Int(1), Int(1), Int(8 | 2 * i64::from(right_to_left)), Null, Int(1)];
            {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                live.surface.viewport = loom_runtime::layout::box_model::Size { width: 420., height: 300. };
                live.surface.right_to_left = right_to_left;
                perform(live, live.surface, &[], &[], Output::Advance).unwrap();
            }
            type_field(id, Typed::Focus(Some(0), None));
            hosted_input(id, &surface, 0., 0., &[Input::List(&[Int(30), Null, Double(x), Double(40.), Null])]).unwrap();
            let (frame, rows) = crate::with_page_snapshot(id, |s| {
                let menu = s.edit_menus[1].unwrap().menu;
                (menu.frame, menu.rows.iter().map(|row| (row.command.clone(), row.frame)).collect::<Vec<_>>())
            }).unwrap();
            assert_eq!(left_edge.map_or(frame.x + frame.width, |_| frame.x), left_edge.unwrap_or(x), "{x} {right_to_left}");
            assert_eq!(frame.y, 40.);
            assert_eq!(rows.iter().map(|row| row.0.clone()).collect::<Vec<_>>(), EditCommand::EDITING);
            for (_, row) in rows {
                assert!(row.x >= frame.x && row.y >= frame.y && row.x + row.width <= frame.x + frame.width && row.y + row.height <= frame.y + frame.height);
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_screen_reader_is_told_the_rows_of_the_edit_menu() {
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        assert_eq!(rows_told(id), []);
        show_menu(id);
        type_reply(id, Typed::Key { code: 125, letter: None, flags: 0 });
        let rows = rows_told(id);
        let told: Vec<_> = rows.iter().map(|(title, enabled, selected)| (title.as_str(), *enabled, *selected)).collect();
        assert_eq!(told, [("Undo", true, true), ("Redo", false, false), ("Cut", true, false), ("Copy", true, false), ("Paste", true, false), ("Delete", true, false), ("Select All", false, false)]);
        assert!(crate::free(id));
    }

    fn rows_told(id: u64) -> Vec<(String, bool, bool)> {
        let data = super::super::queries::query(id, &[Input::Text("editing"), Input::Text("editMenu")]).unwrap();
        if data.is_empty() { return Vec::new() }
        let mut data = &data[..];
        let count = |data: &mut &[u8]| u32::from_le_bytes(data.split_off(..4).unwrap().try_into().unwrap()) as usize;
        (0..count(&mut data)).map(|_| {
            let length = count(&mut data);
            let title = String::from_utf8(data.split_off(..length).unwrap().to_vec()).unwrap();
            data.split_off(..32).unwrap();
            let [enabled, selected] = data.split_off(..2).unwrap().try_into().unwrap();
            (title, enabled != 0, selected != 0)
        }).collect()
    }

    #[test]
    fn a_hosted_page_field_has_its_menu_on_the_page_around_it() {
        use Input::{Double, Int, List, Null};
        for (field, copy) in [("TextField(\"Name\", text: $name)", true), ("TextField(\"Hidden\").secretField(\"hidden\")", false)] {
            let child = field_under_a_menu(field);
            install_field_host();
            let root = open("Rect().frame(width: 320, height: 240)");
            tell_menu(root, &[Int(30), List(&[Int(child as i64), Null]), Double(40.), Double(20.), Null]);
            assert!(is_open(root) && !is_open(child));
            assert_eq!(menu_row(root, "Copy").unwrap().1, copy);
            let (at, _) = menu_row(root, "Paste").unwrap();
            press_at(root, at);
            assert_eq!(release_at(root, at), Some(4));
            assert!(crate::free(child));
            assert!(crate::free(root));
        }
    }

    #[test]
    fn a_busy_hosted_page_gives_no_menu_and_breaks_neither_page() {
        use Input::{Double, Int, List, Null};
        let child = field_under_a_menu("TextField(\"Name\", text: $name)");
        install_field_host();
        let root = open("Rect().frame(width: 320, height: 240)");
        let request = [Int(30), List(&[Int(child as i64), Null]), Double(40.), Double(20.), Null];
        let held = find::<PageHandle>(child).unwrap();
        let guard = held.lock().unwrap();
        assert!(field_list_input(root, 0., 0., &[Input::List(&request)]).is_none());
        drop(guard);
        assert!(!is_open(root));
        tell_menu(root, &request);
        assert!(is_open(root));
        assert!(crate::free(child));
        assert!(crate::free(root));
    }

    #[test]
    fn a_low_window_keeps_only_the_guesses_that_fit() {
        use Input::{Double, Int, List, Null, Text};
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        let guesses = [Text("ward"), Text("wore"), Text("worn")];
        tell_menu(id, &[Int(30), Null, Double(40.), Double(20.), List(&[Text("word"), Int(0), Int(4), List(&guesses)])]);
        let titles: Vec<String> = rows_told(id).into_iter().map(|row| row.0).collect();
        assert_eq!(titles[..3], ["ward", "Ignore Spelling", "Learn Spelling"]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_menu_waiting_for_guesses_is_open_and_nothing_of_it_works() {
        use Input::{Double, Int, List, Null, Text};
        let id = field_under_a_menu("TextField(\"Name\", text: $name)");
        tell_menu(id, &[Int(30), Null, Double(40.), Double(20.), List(&[Text("word"), Int(0), Int(4), Null])]);
        let rows = rows_told(id);
        assert!(!rows.is_empty() && rows.iter().all(|row| !row.1), "{rows:?}");
        let drawn = || crate::with_page_snapshot(id, |s| s.edit_menus.iter().flatten().count()).unwrap();
        assert_eq!(drawn(), 0);
        assert_eq!(command(&type_reply(id, Typed::Key { code: 36, letter: None, flags: 0 })), None);
        type_reply(id, Typed::Key { code: 53, letter: None, flags: 0 });
        assert_eq!(rows_told(id), []);
        assert!(crate::free(id));
    }

    #[test]
    fn the_menu_of_a_secret_field_never_offers_or_runs_cut() {
        secret_field_never_gives("Cut");
    }

    #[test]
    fn the_menu_of_a_secret_field_never_offers_or_runs_copy() {
        secret_field_never_gives("Copy");
    }

    fn secret_field_never_gives(title: &str) {
        let id = field_under_a_menu("TextField(\"Hidden\").secretField(\"hidden\")");
        show_menu(id);
        assert!(menu_row(id, "Paste").unwrap().1);
        type_field(id, Typed::Select([0, 2]));
        show_menu(id);
        assert!(menu_row(id, "Select All").unwrap().1);
        let (at, enabled) = menu_row(id, title).unwrap();
        assert!(!enabled);
        press_at(id, at);
        assert_eq!(release_at(id, at), None);
        let code = if title == "Cut" { 2 } else { 3 };
        for steps in 1..=7 {
            show_menu(id);
            for _ in 0..steps {
                type_reply(id, Typed::Key { code: 125, letter: None, flags: 0 });
            }
            assert_ne!(command(&type_reply(id, Typed::Key { code: 36, letter: None, flags: 0 })), Some(code));
        }
        assert!(crate::free(id));
    }

    #[test]
    fn the_menu_closes_when_its_field_turns_secret_and_the_next_one_gives_nothing() {
        install_field_host();
        let id = open("state name = \"\"\nTextField(\"Word\").secretField(name).frame(width: 200, height: 25)");
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("river"));
        type_field(id, Typed::Select([0, 5]));
        show_menu(id);
        assert!(menu_row(id, "Cut").unwrap().1 && menu_row(id, "Copy").unwrap().1);
        update_first_slot(id, Input::Text("word"));
        tell_menu(id, &[Input::Int(2), Input::Double(40.), Input::Double(20.), Input::Null, Input::Bool(false)]);
        assert!(!is_open(id));
        show_menu(id);
        assert!(!menu_row(id, "Cut").unwrap().1);
        assert!(!menu_row(id, "Copy").unwrap().1);
        assert!(menu_row(id, "Paste").unwrap().1);
        assert!(crate::free(id));
    }

    fn type_reply(id: u64, input: Typed<'_>) -> Vec<u8> {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        type_into(live, input, live.surface).unwrap()
    }

    #[test]
    fn the_menu_of_a_field_offers_what_the_page_can_do() {
        use loom_runtime::controls::keyboard::{COMMAND, SHIFT};
        install_field_host();
        let id = open(r#"
            state name = ""
            state code = ""
            VStack(spacing: 0) {
                TextField("Name", text: $name).frame(width: 200, height: 25)
                TextField("Hidden").secretField("hidden").frame(width: 200, height: 25)
                CodeField(columns: 4, text: $code).frame(width: 200, height: 40)
            }
        "#);
        let offers = |undo, redo, cut, copy, delete, all| Some(vec![undo, redo, cut, copy, 1, delete, all]);
        let menu = || ask_editor(id, "menu");
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(menu(), offers(0, 0, 0, 0, 0, 0));
        type_field(id, Typed::Text("word"));
        assert_eq!(menu(), offers(1, 0, 0, 0, 0, 1));
        type_field(id, Typed::Select([0, 4]));
        assert_eq!(menu(), offers(1, 0, 1, 1, 1, 0));
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND });
        assert_eq!(menu(), offers(0, 1, 0, 0, 0, 0));
        type_field(id, Typed::Key { code: 6, letter: Some("z"), flags: COMMAND | SHIFT });
        assert_eq!(menu().map(|menu| menu[..2].to_vec()), Some(vec![1, 0]));
        type_field(id, Typed::Focus(Some(1), None));
        type_field(id, Typed::Text("word"));
        type_field(id, Typed::Select([0, 4]));
        assert_eq!(menu().map(|menu| menu[2..].to_vec()), Some(vec![0, 0, 1, 1, 0]));
        type_field(id, Typed::Focus(Some(2), None));
        assert_eq!(menu(), offers(0, 0, 0, 0, 0, 0));
        assert!(crate::free(id));
    }

    #[test]
    fn typing_into_a_field_is_the_persons_own_action() {
        use loom_runtime::host::Effect;

        install_field_host();
        let id = open("state name = \"\"\nTextField(\"Name\", text: $name).onChange { emit(\"changed\", newValue) }");
        type_field(id, Typed::Focus(Some(0), None));
        for input in [Typed::Marked { text: "に", start: 1, end: 1 }, Typed::Text("日"), Typed::Text("本")] {
            type_field(id, input);
            let direct = crate::with_page_snapshot(id, |s| {
                s.session.effects().iter().filter_map(|effect| match effect {
                    Effect::Emit { direct, .. } => Some(*direct),
                    _ => None,
                }).collect::<Vec<_>>()
            })
            .unwrap();
            assert_eq!(direct, [true], "{input:?}");
        }
        assert!(crate::free(id));
    }

    #[test]
    fn page_spelling_paints_the_live_edit_and_forgets_a_protected_field() {
        install_field_host();
        let id = hosted(r#"
            state hidden = false
            state name = ""
            TextField("Name", text: $name).lineLimit(3).secure(hidden).frame(width: 200, height: 50)
        "#);
        let checker = crate::spelling::given(b"SET UTF-8\n", b"1\nhello\n");
        let check = || super::super::spelling::check(id, checker.id, 0, true, true, None).unwrap();
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Paste("hello wrold "));
        check();
        let handle = find::<PageHandle>(id).unwrap();
        let identity = handle.lock().unwrap().as_mut().unwrap().page.focused_identity().unwrap();
        let marks = || crate::with_page_snapshot(id, |s| {
            let at = s.layout.mounted_instance(identity)?;
            let field = s.layout.misspelled(s.layout.element(at as usize)?)?;
            Some((field.edit.text().to_owned(), field.marks.clone()))
        }).unwrap();
        assert_eq!(marks(), Some(("hello wrold ".into(), vec![6..11])));
        type_field(id, Typed::Select([0, 0]));
        type_field(id, Typed::Paste("👍 "));
        check();
        assert_eq!(marks(), Some(("👍 hello wrold ".into(), vec![9..14])));
        update_first_slot(id, Input::Bool(true));
        check();
        assert_eq!(marks(), None);
        assert!(handle.lock().unwrap().as_ref().unwrap().spelling.is_empty());
        assert!(crate::free(checker.id));
        assert!(crate::free(id));
    }

    fn hear(id: u64, revision: i64, focused: bool, answer: Option<(u64, &[i64])>) -> (bool, Option<(u64, usize, String)>) {
        let ends: Vec<_> = answer.map_or_else(Vec::new, |(_, ends)| ends.iter().map(|&end| Input::Int(end)).collect());
        let mut request = vec![Input::Text("pageSpell"), Input::Null, Input::Int(revision), Input::Bool(focused)];
        if let Some((stamp, _)) = answer {
            request.extend([Input::Int(stamp as i64), Input::List(&ends)]);
        }
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let reply = crate::page::queries::answer(id, live, &request, &mut crate::page::Reason::Unavailable).unwrap();
        let asks = reply.len() > 1;
        (reply[0] == 1, asks.then(|| {
            let number = |at: usize| u64::from_le_bytes(reply[at..at + 8].try_into().unwrap());
            (number(1), number(9) as usize, String::from_utf8(reply[21..].to_vec()).unwrap())
        }))
    }

    fn marked(id: u64) -> Vec<std::ops::Range<usize>> {
        let identity = find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.focused_identity();
        let Some(identity) = identity else { return Vec::new() };
        crate::with_page_snapshot(id, |s| {
            let at = s.layout.mounted_instance(identity)?;
            Some(s.layout.misspelled(s.layout.element(at as usize)?).map_or_else(Vec::new, |field| field.marks.clone()))
        }).flatten().unwrap_or_default()
    }

    #[test]
    fn a_host_checker_hears_only_what_changed_and_an_old_answer_is_dropped() {
        install_field_host();
        let id = hosted("state name = \"\"\nTextField(\"Name\", text: $name).lineLimit(9).frame(width: 300, height: 200)");
        assert_eq!(hear(id, 0, true, None), (false, None));
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(hear(id, 0, true, None), (false, None));
        type_field(id, Typed::Paste("first line\nhello wrold "));
        let (_, asked) = hear(id, 0, true, None);
        let (stamp, start, text) = asked.unwrap();
        assert_eq!((start, text.as_str()), (0, "first line\nhello wrold "));
        assert_eq!(hear(id, 0, true, Some((stamp, &[17, 22]))), (true, None));
        assert_eq!(marked(id), [17..22]);
        assert_eq!(hear(id, 0, true, None), (false, None));
        type_field(id, Typed::Text("x"));
        let (stamp, start, text) = hear(id, 0, true, None).1.unwrap();
        assert_eq!((start, text.as_str()), (23, "x"));
        assert_eq!(hear(id, 0, true, Some((stamp, &[0, 1]))).1, None);
        assert_eq!(marked(id), [17..22]);
        type_field(id, Typed::Text(" "));
        let (stamp, ..) = hear(id, 0, true, None).1.unwrap();
        type_field(id, Typed::Text("y"));
        assert_eq!(hear(id, 0, true, Some((stamp, &[0, 1]))).1, None);
        assert_eq!(marked(id), [17..22]);
        let (stamp, ..) = hear(id, 0, true, None).1.unwrap();
        type_field(id, Typed::Marked { text: "z", start: 1, end: 1 });
        assert_eq!(hear(id, 0, true, Some((stamp, &[0, 1]))).1, None);
        assert_eq!(hear(id, 0, true, None).1, None);
        assert_eq!(marked(id), [17..22]);
        type_field(id, Typed::Unmark);
        let (stamp, ..) = hear(id, 0, true, None).1.unwrap();
        type_field(id, Typed::Focus(None, None));
        hear(id, 0, false, Some((stamp, &[0, 1])));
        assert!(hear(id, 0, false, None).1.is_some());
        assert_eq!(hear(id, 1, false, None).1.unwrap().1, 0);
        assert!(crate::free(id));
    }

    fn substring(id: u64) -> Option<Vec<u8>> {
        let handle = find::<PageHandle>(id).unwrap();
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        super::track_editor(live);
        let (field, lease) = live.editing;
        let parts = [Input::Int(id as i64), Input::Int(field?.0 as i64), Input::Int(lease as i64)];
        let request = [Input::Text("editing"), Input::List(&parts), Input::Text("substring"), Input::Int(0), Input::Int(5)];
        let answer = crate::page::queries::answer(id, live, &request, &mut crate::page::Reason::Unavailable);
        let current = [Input::Text("editing"), Input::Null, Input::Text("substring"), Input::Int(0), Input::Int(5)];
        assert_eq!(crate::page::queries::answer(id, live, &current, &mut crate::page::Reason::Unavailable), answer);
        answer
    }

    #[test]
    fn input_client_state_matches_the_editor_without_returning_its_text() {
        install_field_host();
        for extra in ["", ".secure(true)", ".contentType(\"username\")"] {
            let id = hosted(&format!("state name = \"\"\nTextField(\"Name\", text: $name){extra}.frame(width: 200, height: 50)"));
            let state = || super::super::queries::query(id, &[Input::Text("editing"), Input::Text("state")]).unwrap();
            assert!(state().is_empty());
            for input in [
                Typed::Focus(Some(0), None),
                Typed::Text("a🦆b"),
                Typed::Marked { text: "かな", start: 1, end: 1 },
                Typed::Unmark,
            ] {
                type_field(id, input);
                let full = token_editor(id);
                let number = |at: usize| u32::from_le_bytes(full[at..at + 4].try_into().unwrap());
                let length = number(20);
                let at = 24 + length as usize;
                let (anchor, caret) = (number(at + 4), number(at + 8));
                let entered = length > 0 || anchor.max(caret) > 0;
                let expected = [
                    number(at) | u32::from(entered) << 4, anchor.min(caret), anchor.abs_diff(caret),
                    number(at + 12), number(at + 16) - number(at + 12),
                ];
                assert_eq!(state(), expected.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>());
            }
            type_field(id, Typed::Focus(None, None));
            assert!(state().is_empty());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_host_checker_never_gets_the_text_of_a_private_field() {
        install_field_host();
        for field in [
            "TextField(\"Name\", text: $name).lineLimit(3).secure(true)",
            "TextField(\"Name\").lineLimit(3).secretField(\"pin\")",
            "CodeField(count: 4)",
            "TextField(\"Name\", text: $name).lineLimit(3).contentType(\"password\")",
            "TextField(\"Name\", text: $name).lineLimit(3).contentType(\"oneTimeCode\")",
        ] {
            let id = hosted(&format!("state name = \"wrold \"\n{field}.frame(width: 200, height: 50)"));
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Text("1234"));
            assert_eq!(hear(id, 0, true, None), (false, None), "{field}");
            assert_eq!(substring(id), None, "{field}");
            assert!(crate::free(id));
        }
        let id = hosted("state hidden = false\nstate name = \"\"\nTextField(\"Name\", text: $name).lineLimit(3).secure(hidden).frame(width: 200, height: 50)");
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Paste("hello wrold "));
        let (stamp, ..) = hear(id, 0, true, None).1.unwrap();
        hear(id, 0, true, Some((stamp, &[6, 11])));
        assert_eq!(marked(id), [6..11]);
        update_first_slot(id, Input::Bool(true));
        assert_eq!(hear(id, 1, true, None).1, None);
        assert_eq!(marked(id), []);
        assert!(find::<PageHandle>(id).unwrap().lock().unwrap().as_ref().unwrap().spelling.is_empty());
        assert!(crate::free(id));
    }

    #[test]
    fn a_field_gives_no_word_to_guess_once_it_is_secret() {
        install_field_host();
        let id = hosted(r#"
            state hidden = false
            state name = "wrold"
            TextField("Name", text: $name).lineLimit(3).secure(hidden).frame(width: 200, height: 50)
        "#);
        let checker = crate::spelling::given(b"SET UTF-8\n", b"1\nhello\n").id;
        let asked = || crate::page::spelling::check(id, checker, 0, true, true, Some(1)).unwrap().word.id;
        type_field(id, Typed::Focus(Some(0), None));
        let word = asked();
        assert!(word != 0 && crate::free(word));
        update_first_slot(id, Input::Bool(true));
        assert_eq!(asked(), 0);
        assert!(crate::free(checker));
        assert!(crate::free(id));
    }

    #[test]
    fn a_program_checks_only_a_field_of_many_lines_and_hears_when_words_are_known() {
        install_field_host();
        let marks = |lines: &str| {
            let id = hosted(&format!(r#"
                state name = ""
                TextField("Name", text: $name){lines}.frame(width: 200, height: 50)
            "#));
            let checker = crate::spelling::given(b"SET UTF-8\n", b"1\nhello\n");
            type_field(id, Typed::Focus(Some(0), None));
            type_field(id, Typed::Paste("hello wrold "));
            let mut found = vec![crate::spell_page(id, checker.id, 0, false).unwrap()];
            while found[found.len() - 1].is_pending {
                std::thread::sleep(std::time::Duration::from_millis(1));
                found.push(crate::spell_page(id, checker.id, found[found.len() - 1].revision, false).unwrap());
            }
            assert!(crate::spell_page(id, 0, 0, false).is_none());
            type_field(id, Typed::Paste("wrold "));
            let at_once = crate::spell_page(id, checker.id, found[found.len() - 1].revision, true).unwrap();
            assert!(crate::free(checker.id));
            assert!(crate::free(id));
            [found.iter().any(|found| found.is_changed), at_once.is_changed]
        };
        assert_eq!(marks(".lineLimit(3)"), [true; 2]);
        assert_eq!(marks(""), [false; 2]);
    }

    #[test]
    fn the_spelling_of_a_field_hears_what_is_seen_and_typed_but_never_a_secret() {
        install_field_host();
        let id = open(r#"
            state name = "one"
            VStack(spacing: 0) {
                TextField("Name", text: $name).frame(width: 200, height: 50)
                TextField("Hidden").secretField("hidden").frame(width: 200, height: 50)
            }
        "#);
        let heard = || {
            let handle = find::<PageHandle>(id)?;
            let guard = handle.lock().ok()?;
            let live = guard.as_ref()?;
            Some((super::seen_units(live)?, live.page.field_edit()?.is_typing()))
        };
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(heard(), Some((0..3, false)));
        type_field(id, Typed::Text(" two"));
        assert_eq!(heard(), Some((0..7, true)));
        type_field(id, Typed::Select([2, 2]));
        assert_eq!(heard(), Some((0..7, false)));
        type_field(id, Typed::Paste("x"));
        assert_eq!(heard(), Some((0..8, false)));
        type_field(id, Typed::Focus(Some(1), None));
        type_field(id, Typed::Text("word"));
        assert_eq!(heard(), None);
        assert!(crate::free(id));
    }

    #[test]
    fn a_press_a_drag_and_shift_select_the_text_of_a_field() {
        install_field_host();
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
        assert_eq!(send(3.12, &pull(110.)), (0, 31));
        assert_eq!(send(3.15, &pull(90.)), (0, 10));
        assert_eq!(send(3.2, &release), (0, 10));
        assert_eq!(send(3.3, &pull(110.)), (0, 10));
        assert_eq!(send(4., &press(30., 3, false)), (0, 31));
        assert_eq!(send(4.1, &pull(50.)), (0, 31));
        assert_eq!(send(4.2, &release), (0, 31));
        assert_eq!(send(5., &press(30., 4, true)), (0, 31));
        assert!(crate::free(id));
    }

    #[test]
    fn replacing_a_pressed_branch_does_not_transfer_the_release() {
        use Input::{Bool, Int, Null};
        use loom_runtime::{model::SlotId, session::Event};
        let id = open(r#"state live = true
            if live { Rect().frame(width: 100, height: 50).onTap { emit("chosen") } }
            else { Rect().frame(width: 100, height: 50).onTap { emit("other") } }"#);
        let press = [Int(0), Int(100), Int(50), Int(1)];
        let release = [Int(1), Int(100), Int(50), Null, Bool(false)];
        asked(id, &press);
        {
            let handle = find::<PageHandle>(id).unwrap();
            let mut page = handle.lock().unwrap();
            let live = page.as_mut().unwrap();
            live.page.with_session(|s| s.step(&[Event::Set(SlotId(0), Bool(false))])).unwrap();
            perform(live, live.surface, &[], &[], Output::Advance).unwrap();
        }
        asked(id, &release);
        crate::with_page_snapshot(id, |s| assert!(s.session.effects().is_empty())).unwrap();
        asked(id, &press);
        asked(id, &release);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.effects().len(), 1)).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn only_a_removed_row_of_a_list_gets_the_end_of_its_press() {
        use Input::{Bool, Int, Null};
        use loom_runtime::{model::{SlotId, Value}, session::Event};
        for list in [true, false] {
            let id = open(&format!(r#"state rows = 2
                {} {{ for row in range(rows) key row {{
                    Rect().frame(width: 100, height: 50).onPress {{ emit("press", row, pressed) }}
                }} }}"#, if list { "List(spacing: 0)" } else { "VStack(spacing: 0)" }));
            let press = [Int(0), Int(100), Int(75), Int(1)];
            let release = [Int(1), Int(100), Int(75), Null, Bool(false)];
            let heard = || crate::with_page_snapshot(id, |s| {
                s.session.effects().iter().filter_map(|effect| match effect {
                    loom_runtime::host::Effect::Emit { args, .. } => Some(args.clone()),
                    _ => None,
                }).collect::<Vec<_>>()
            }).unwrap();
            asked(id, &press);
            assert_eq!(heard(), [[Value::Int(1), Value::Bool(true)]]);
            {
                let handle = find::<PageHandle>(id).unwrap();
                let mut page = handle.lock().unwrap();
                let live = page.as_mut().unwrap();
                live.page.with_session(|s| s.step(&[Event::Set(SlotId(0), Int(1))])).unwrap();
                perform(live, live.surface, &[], &[], Output::Advance).unwrap();
            }
            asked(id, &release);
            assert_eq!(heard(), if list { vec![vec![Value::Int(1), Value::Bool(false)]] } else { Vec::new() });
            asked(id, &release);
            assert!(heard().is_empty());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_menu_pick_can_only_anchor_its_own_occurrence_during_release() {
        use Input::{Bool, Int, Null, Text};
        let id = open(r#"VStack(spacing: 0) {
            Rect().frame(width: 200, height: 50).onTap { emit("pick", 0) }.id("first")
            Rect().frame(width: 200, height: 50).onTap { emit("pick", 1) }.id("second")
        }"#);
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        assert!(super::super::page_presented(id, revision));
        let anchor = |name, action| super::super::queries::query(id, &[Text("popoverAnchor"), Text(name), Null, Int(0), action]);
        assert!(anchor("first", Null).is_some());
        asked(id, &[Int(0), Int(100), Int(75), Int(1)]);
        asked(id, &[Int(1), Int(100), Int(75), Null, Bool(false)]);
        assert!(anchor("second", Bool(true)).is_some());
        assert!(anchor("first", Bool(true)).is_none());
        asked(id, &[Int(7)]);
        assert!(anchor("second", Bool(true)).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn sticker_popover_uses_the_pressed_occurrence_among_repeated_names() {
        use Input::{Bool, Int, Null, Text};
        let id = open(r#"VStack(spacing: 0) {
            for row in [0, 1] key row {
                ZStack {
                    Rect().frame(width: 12, height: 12).id("sticker")
                }.frame(width: 200, height: 50).id("sticker").onTap { emit("pick", row) }
            }
        }"#);
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        assert!(super::super::page_presented(id, revision));
        let anchor = |scope| super::super::queries::query(id, &[Text("popoverAnchor"), Text("sticker"), Null, Int(0), scope]);
        assert!(anchor(Null).is_none());
        asked(id, &[Int(0), Int(10), Int(75), Int(1)]);
        asked(id, &[Int(1), Int(10), Int(75), Null, Bool(false)]);
        let held = anchor(Bool(true)).expect("the pressed sticker owns the popover");
        assert_eq!(anchor(Text("opening")).as_ref(), Some(&held));
        assert_eq!(f64::from_le_bytes(held[24..32].try_into().unwrap()), 50.);
        let lent = |target| super::super::queries::query(id, &[Text("lentRow"), target]);
        assert_eq!(lent(Bool(true)).expect("the pressed sticker is lent")[..8], held[8..16]);
        let pressed = || super::super::queries::query(id, &[Text("openingId")]).unwrap();
        assert_eq!(pressed(), [&7_u32.to_le_bytes()[..], b"sticker"].concat());
        asked(id, &[Int(7)]);
        assert_eq!(pressed(), [0; 4]);
        assert!(anchor(Text("opening")).is_none());
        assert!(lent(Bool(true)).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn a_readers_press_opens_a_menu_at_the_pressed_button_as_a_click_does() {
        use Input::{Bool, Double, Int, Null, Text};
        for press in [".onTap", ".onAccessibilityPress"] {
            let id = hosted(&format!(r#"state open = false
                VStack(spacing: 0) {{
                    Rect().frame(width: 200, height: 50).accessibility("Compose", role: "button"){press} {{ open = true; emit("menu") }}.id("compose")
                    Rect().frame(width: 200, height: 50).id("other")
                }}"#));
            let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
            assert!(super::super::page_presented(id, revision));
            let anchor = |name, scope| super::super::queries::query(id, &[Text("popoverAnchor"), Text(name), Null, Int(0), scope]);
            let shown = anchor("compose", Null).unwrap();
            let rows = told(id, false).unwrap();
            let identity = rows[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
            let data = written(&[Int(identity), Bool(false), Int(0), Null, Text(""), Int(0), Int(0), Int(200), Int(100), Double(0.)]);
            let answer = accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()));
            assert_eq!(answer.state, crate::DONE);
            let bytes = find::<Vec<u8>>(answer.id).unwrap();
            assert!(bytes.windows(9).any(|w| w == b"\x83\x04\0\0\0menu"), "{press}");
            assert!(crate::free(answer.id));
            assert_ne!(crate::with_page_snapshot(id, |s| s.revision).unwrap(), revision);
            assert_eq!(anchor("compose", Null).unwrap(), shown);
            assert_eq!(anchor("compose", Text("opening")).unwrap(), shown);
            assert!(anchor("other", Bool(true)).is_none());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_tap_that_changes_the_page_opens_a_popover_at_another_named_view() {
        use Input::{Bool, Double, Int, Null, Text};
        let id = open(r#"state taps = 0
        VStack(spacing: 0) {
            Rect().frame(width: 200, height: 50).id("badge")
            Rect().frame(width: 200, height: 50).id("change").onTap { taps = taps + 1; emit("pick", "badge") }
            Rect().frame(width: 200, height: 10 + taps)
        }"#);
        let revision = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let shown = revision();
        assert!(super::super::page_presented(id, shown));
        let anchor = |name, scope| super::super::queries::query(id, &[Text("popoverAnchor"), Text(name), Null, Double(0.), scope]);
        let badge = anchor("badge", Null).unwrap();
        asked(id, &[Int(0), Int(100), Int(75), Int(1)]);
        asked(id, &[Int(1), Int(100), Int(75), Null, Bool(false)]);
        assert_ne!(revision(), shown);
        assert_eq!(anchor("badge", Text("opening")).as_ref(), Some(&badge));
        assert!(anchor("badge", Bool(true)).is_none());
        assert_eq!(anchor("badge", Null).as_ref(), Some(&badge));
        asked(id, &[Int(7)]);
        assert_eq!(anchor("badge", Text("opening")).as_ref(), Some(&badge));
        assert!(crate::free(id));
    }

    #[test]
    fn a_menu_pick_anchors_the_named_row_around_the_pressed_button() {
        use Input::{Bool, Int, Null, Text};
        let id = open(r#"VStack(spacing: 0) {
            for i in range(0, 2) key i {
                if i >= 0 {
                    VStack(spacing: 0) { Rect().frame(width: 190, height: 40).onTap { emit("pick", i) } }.padding(5).id("menu." + str(i))
                }
            }
        }"#);
        let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
        assert!(super::super::page_presented(id, revision));
        let anchor = |name, action| super::super::queries::query(id, &[Text("popoverAnchor"), Text(name), Null, Int(0), action]);
        let row = anchor("menu.1", Null).unwrap();
        asked(id, &[Int(0), Int(100), Int(75), Int(1)]);
        asked(id, &[Int(1), Int(100), Int(75), Null, Bool(false)]);
        assert!(anchor("menu.1", Bool(true)).unwrap().ends_with(&row[row.len() - 32..]));
        assert!(anchor("menu.0", Bool(true)).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn busy_release_does_not_replay_the_press() {
        use Input::{Bool, Int, List, Null};
        let id = open(r#"Rect().frame(width: 200, height: 100).onTap { emit("tap") }"#);
        let handle = find::<PageHandle>(id).unwrap();
        asked(id, &[Int(0), Int(30), Int(20), Int(1)]);
        let release = [Int(1), Int(30), Int(20), Null, Bool(false)];
        {
            let _guard = handle.lock().unwrap();
            let surface = [200, 100, 0, 1, 1, 0, 1, 1].map(Int);
            let data = written(&[List(&surface), List(&[]), List(&[Int(0); 3]), List(&[List(&release)])]);
            let answer = dispatch(id, Some(&[b"LPI1", &data[..]].concat()));
            assert_eq!(answer.reason, super::super::Reason::Busy as u32);
        }
        asked(id, &release);
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.effects().len(), 1)).unwrap();
        asked(id, &release);
        crate::with_page_snapshot(id, |s| assert!(s.session.effects().is_empty())).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn selectable_text_keeps_the_press_from_its_parent() {
        use Input::{Bool, Int, Null};
        for (target, expected) in [("", 0), (r#".onTap { emit("text") }"#, 1)] {
            let doc = test_document(&format!(r#"HStack {{ Text("Read").selectable(){target} }}
                .frame(width: 200, height: 100).tapOnPress().onTap {{ emit("row") }}"#));
            let id = super::super::host::tests::hosted_document(&doc, 1);
            asked(id, &[Int(0), Int(100), Int(50), Int(1)]);
            crate::with_page_snapshot(id, |s| assert!(s.session.effects().is_empty())).unwrap();
            asked(id, &[Int(1), Int(100), Int(50), Null, Bool(false)]);
            crate::with_page_snapshot(id, |s| assert_eq!(s.session.effects().len(), expected)).unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn direct_input_is_scoped_to_the_activation() {
        use Input::{Bool, Int, Null, Text};
        let id = open(r#"
            Rect().frame(width: 200, height: 100)
                .onHover { emit("hover") }
                .onTap { emit("tap") }
        "#);
        let check = |event: &[Input<'_>], expected: Option<(&str, u8)>| {
            asked(id, event);
            crate::with_page_snapshot(id, |snap| {
                let mut w = frame::Writer(Vec::new());
                frame::effects(&mut w, snap.session, true).unwrap();
                let mut bytes = w.0.as_slice();
                assert_eq!(count(&mut bytes), usize::from(expected.is_some()), "{event:?}");
                if let Some((name, tag)) = expected {
                    assert_eq!(bytes.split_off_first(), Some(&tag), "{event:?}");
                    assert_eq!(text(&mut bytes), name);
                    assert_eq!(count(&mut bytes), 0);
                }
                assert!(bytes.is_empty());
            }).unwrap();
        };
        check(&[Int(2), Int(10), Int(10), Null, Bool(false)], Some(("hover", 3)));
        check(&[Int(0), Int(10), Int(10), Int(1)], None);
        check(&[Int(1), Int(10), Int(10), Null, Bool(false)], Some(("tap", 131)));
        check(&[Int(5), Bool(true)], None);
        for key in ["return", "space"] {
            check(&[Int(4), Text(key), Bool(false)], Some(("tap", 131)));
            check(&[Int(4), Text(key), Bool(true)], (key == "return").then_some(("tap", 3)));
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_second_click_is_direct_input_unless_its_press_was_cancelled() {
        use Input::{Bool, Int, Null};
        let id = open(r#"Rect().frame(width: 200, height: 100).onTap { emit("tap") }.onDoubleTap { emit("double") }"#);
        for (cancelled, clicks, expected) in [(false, 2, &["double", "tap"][..]), (false, 3, &["tap"]), (true, 2, &[])] {
            asked(id, &[Int(0), Int(10), Int(10), Int(clicks)]);
            asked(id, &[Int(1), Int(10), Int(10), Null, Bool(cancelled), Int(clicks)]);
            crate::with_page_snapshot(id, |snap| {
                let mut w = frame::Writer(Vec::new());
                frame::effects(&mut w, snap.session, true).unwrap();
                let mut bytes = w.0.as_slice();
                assert_eq!(count(&mut bytes), expected.len(), "{cancelled} {clicks}");
                for name in expected {
                    assert_eq!(bytes.split_off_first(), Some(&131), "{name}");
                    assert_eq!(text(&mut bytes), *name);
                    assert_eq!(count(&mut bytes), 0);
                }
            }).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_held_body_takes_the_second_click() {
        use Input::{Bool, Double, Int, Null, Text};
        let id = open(r#"state log = ""
        Physics(gravity: [0, 0]) { Rect().frame(width: 40, height: 40).body(drag: true) }
            .frame(width: 200, height: 100).onDoubleTap { log = log + "double" }"#);
        for (held, expected) in [(true, ""), (false, "double")] {
            let body = |phase| crate::page::queries::query(id, &[Text("physicsPointer"), Int(phase), Double(10.), Double(10.)]);
            asked(id, &[Int(0), Int(10), Int(10), Int(2)]);
            assert!(!held || body(4).is_some());
            asked(id, &[Int(1), Int(10), Int(10), Null, Bool(false), Int(2)]);
            assert_eq!(body(6).is_some(), held);
            crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), expected)).unwrap();
        }
        assert!(crate::free(id));
    }

    #[test]
    fn focused_key_requires_a_live_enabled_occurrence() {
        use Input::{Bool, Int, Null, Text};
        let id = open(r#"
            state seen = ""
            VStack {
                for i in range(2) key i {
                    Rect().frame(width: 80, height: 30).disabled(i == 0).id("same").onTap { seen = seen + "x" }
                }
            }
        "#);
        let next = super::super::queries::query(id, &[Text("tabStop"), Bool(true), Null]).unwrap();
        let identity = i64::from_le_bytes(next[12..20].try_into().unwrap());
        let key = |target, name, repeats| {
            let bytes = written(&[Text("focusKey"), Int(target), Text(name), Bool(repeats)]);
            dispatch(id, Some(&[b"LPS1LPI1", &bytes[..]].concat())).state
        };
        assert_ne!(key(identity ^ 1, "return", false), crate::DONE);
        assert_eq!(key(identity, "up", false), crate::DONE);
        assert_eq!(key(identity, "return", false), crate::DONE);
        assert_eq!(super::super::queries::query(id, &[Text("lentRow"), Bool(true)]).unwrap()[..8], identity.to_le_bytes());
        assert_eq!(key(identity, "return", true), crate::DONE);
        crate::with_page_snapshot(id, |snap| {
            assert_eq!(snap.session.values().text(snap.session.state()[0]).unwrap(), "xx");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_key_that_removes_its_button_keeps_the_tab_place() {
        use super::super::{Event, Output, SlotId, perform, queries::query};
        use Input::{Bool, Double, Int, Null, Text};
        let id = open(r#"state shown = true
            VStack {
                Rect().frame(width: 80, height: 20).onTap {}
                if shown { Rect().frame(width: 80, height: 20).onTap { shown = false } }
                Rect().frame(width: 80, height: 20).onTap {}
                Rect().frame(width: 80, height: 20).onTap {}
            }"#);
        let handle = find::<PageHandle>(id).unwrap();
        let stop = |forward, from| {
            let row = query(id, &[Text("tabStop"), Bool(forward), from]).unwrap();
            i64::from_le_bytes(row[12..20].try_into().unwrap())
        };
        let ring = |target| query(id, &[Text("tabRing"), Int(target), Null, Double(0.)]).unwrap() != u32::MAX.to_le_bytes();
        let input = |event| {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let inputs = [TimedInput { time: live.surface.now, event }];
            live.page.step_inputs(&[], &inputs, live.surface, &mut live.metrics, |_, _, _| Tap::default()).unwrap();
        };
        let advance = |events: &[Event<'_>]| {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            perform(live, live.surface, events, &[], Output::Advance).unwrap();
        };
        let first = stop(true, Null);
        for (key, held, blurs) in [("space", true, false), ("space", false, false), ("return", false, false), ("return", false, true)] {
            advance(&[Event::Set(SlotId(0), Bool(true))]);
            let button = stop(true, Int(first));
            let next = stop(true, Int(button));
            if held {
                let at = super::super::queries::instance(&handle.lock().unwrap().as_ref().unwrap().page, button);
                input(Control::Focus(at));
                input(Control::Key(key));
            } else {
                assert!(ring(button));
                let bytes = written(&[Text("focusKey"), Int(button), Text(key), Bool(false)]);
                assert_eq!(dispatch(id, Some(&[b"LPS1LPI1", &bytes[..]].concat())).state, crate::DONE);
            }
            advance(&[]);
            assert!(!ring(button));
            if blurs { input(Control::Focus(None)) }
            assert_eq!(stop(true, Null), if blurs { first } else { next }, "{key} {held}");
            if !blurs { assert_eq!(stop(false, Null), first, "{key} {held}") }
            input(Control::Focus(None));
        }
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
        let surface = [200, 100, 0, 1, 1, 4096, 1, 1].map(Input::Int);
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
    fn hosted_typing_and_paste_undo_in_the_same_groups_as_swift() {
        replay_typing(
            include_str!("../../../../Tests/Fixtures/events/typing-undo.json"),
            include_str!("../../../../Tests/Fixtures/events/typing-undo.txt"),
            "",
            &[18, 11],
        );
    }

    #[test]
    fn hosted_word_keys_follow_the_swift_selection_and_undo_history() {
        replay_typing(
            include_str!("../../../../Tests/Fixtures/events/typing-words.json"),
            include_str!("../../../../Tests/Fixtures/events/typing-words.txt"),
            if cfg!(windows) { include_str!("../../../tools/tests/typing/words-windows.txt") } else { "" },
            &[11, 10, 6, 6],
        );
    }

    fn follow_answers(state: &mut (String, [usize; 2], usize), answers: &[&str]) {
        for line in answers {
            if let Some(s) = line.strip_prefix("text ") {
                state.0 = loom_compiler::json::parse(s).unwrap().as_str().unwrap().to_owned();
            } else if let Some(s) = line.strip_prefix("selection ") {
                let (a, b) = s.split_once(' ').unwrap();
                state.1 = [a.parse().unwrap(), b.parse().unwrap()];
            } else if let Some(s) = line.strip_prefix("undo ") {
                state.2 = s.parse().unwrap();
            }
        }
    }

    fn replay_typing(fixture: &str, recording: &str, replaced: &str, expected: &[usize]) {
        use Input::{Int, Null, Text};
        use loom_compiler::json::parse;
        use loom_runtime::controls::keyboard::{COMMAND, CONTROL};

        install_field_host();
        let fixture = parse(fixture).unwrap();
        let page = fixture.as_record().unwrap().get("page").unwrap().as_record().unwrap();
        let lines = page.get("loom").unwrap().as_list().unwrap();
        let source = lines.iter().map(|v| v.as_str().unwrap()).collect::<Vec<_>>().join("\n");
        let document = test_document(&source);
        let mut counts = Vec::new();
        let mut replaced: Vec<_> = replaced.split("\n> ").skip(1).map(|block| block.split_once('\n').unwrap()).collect();
        for sequence in recording.split("== ").skip(1) {
            let id = crate::page::host::tests::hosted_surface(&document, 0, 0);
            let mut steps = 0;
            let mut identity = None;
            let mut recorded = (String::new(), [0, 0], 0);
            for block in sequence.split("\n> ").skip(1) {
                let mut lines = block.trim_end().lines();
                let step = lines.next().unwrap();
                let value = parse(step).unwrap();
                let event = value.as_record().unwrap();
                let string = |key| event.get(key).unwrap().as_str().unwrap();
                match string("kind") {
                    "open" => continue,
                    "set" => {
                        assert_eq!(string("state"), "name");
                        update_first_slot(id, Text(string("to")));
                        continue;
                    }
                    "focus" => {
                        asked(id, &[Int(16), Text(string("id")), Int(0)]);
                        asked(id, &[Int(19)]);
                    }
                    "type" => {
                        for letter in loom_strings::characters(string("text")) {
                            asked(id, &[Int(12), Text(letter)]);
                        }
                    }
                    "paste" => {
                        asked(id, &[Int(13), Text(string("text"))]);
                    }
                    "key" => {
                        let key = string("key");
                        let mut flags = 0;
                        if let Some(modifiers) = event.get("modifiers") {
                            for held in modifiers.as_list().unwrap() {
                                flags |= match held.as_str().unwrap() {
                                    "ctrl" => COMMAND | CONTROL,
                                    "shift" => SHIFT,
                                    _ => panic!("{step}"),
                                };
                            }
                        }
                        let letter = if loom_strings::character_length(key) == 1 { Text(key) } else { Null };
                        asked(id, &[Int(11), Text(key), letter, Int(flags.into())]);
                    }
                    _ => panic!("{step}"),
                }
                let answers: Vec<_> = lines.map(|line| line.strip_prefix("  ").unwrap()).collect();
                let mut current = answers.clone();
                if let Some(at) = replaced.iter().position(|(at, _)| at.trim_end() == step) {
                    for line in replaced.remove(at).1.lines() {
                        if let Some(old) = line.strip_prefix("  - ") {
                            current.remove(current.iter().position(|answer| *answer == old).unwrap());
                        } else if let Some(new) = line.strip_prefix("  + ") {
                            current.push(new);
                        }
                    }
                }
                let mut state = recorded.clone();
                follow_answers(&mut state, &current);
                follow_answers(&mut recorded, &answers);
                let field = asked(id, &[Int(17)]);
                let reply = field.strip_prefix(b"LPU1").unwrap();
                let (found, mut data) = reply.split_at(8);
                assert_eq!(identity.get_or_insert_with(|| found.to_vec()), found, "{step}");
                let shown = text(&mut data);
                let [_, anchor, caret, _, _, depth] = [(); 6].map(|_| count(&mut data));
                assert_eq!((shown, [anchor, caret], depth), state, "{step}");
                steps += 1;
            }
            assert!(crate::free(id));
            counts.push(steps);
        }
        assert!(replaced.is_empty(), "{replaced:?}");
        assert_eq!(counts, expected);
    }

    #[test]
    fn backspace_can_refill_a_masked_field_without_exposing_its_text() {
        let id = open(r#"state pin = ""
            TextField("Password", text: $pin).secure().onRemove { pin = "R" }"#);
        type_field(id, Typed::Focus(Some(0), None));
        let answer = asked(id, &[Input::Int(11), Input::Text("backspace"), Input::Null, Input::Int(0)]);
        assert_eq!(told_things(&answer), "0 4 none");
        type_field(id, Typed::Text("z"));
        crate::with_page_snapshot(id, |s| {
            assert_eq!(s.session.values().text(s.session.state()[0]).unwrap(), "Rz");
            assert_eq!(s.layout.active_field(0).unwrap().edit.text(), "••");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn only_backspace_in_an_empty_field_calls_its_remove_action() {
        use Input::{Int, Null, Text};
        let id = open(r#"
            state note = "x"
            VStack(spacing: 0) {
                TextField("First").frame(height: 40).onRemove { note = "wrong" }
                TextField("Second", text: $note).frame(height: 40).onRemove { if id == nil { note = "removed" } }
            }
        "#);
        let key = |name| told_things(&asked(id, &[Int(11), Text(name), Null, Int(0)]));
        let current = || {
            let handle = find::<PageHandle>(id).unwrap();
            let live = handle.lock().unwrap();
            live.as_ref().unwrap().page.field_edit().unwrap().text().to_owned()
        };
        type_field(id, Typed::Focus(Some(1), None));
        type_field(id, Typed::Select([0, 0]));
        assert_eq!(key("backspace"), "");
        assert_eq!(current(), "x");
        type_field(id, Typed::Select([1, 1]));
        assert_eq!(key("backspace"), "");
        assert_eq!(current(), "");
        assert_eq!(key("delete"), "");
        assert_eq!(key("backspace"), "0 4 none");
        assert_eq!(current(), "removed");
        type_field(id, Typed::Text("!"));
        assert_eq!(current(), "removed!");
        assert!(crate::free(id));
    }

    #[test]
    fn the_window_reads_the_swift_selection_and_clipboard_during_composition() {
        replay_composition(include_str!("../../../runtime/tests/fixtures/composition-clipboard.txt"), 25);
    }

    #[test]
    fn the_window_reads_the_caret_after_up_and_down_during_composition() {
        replay_composition(include_str!("../../../runtime/tests/fixtures/composition-arrows.txt"), 18);
    }

    fn replay_composition(recording: &str, expected_steps: usize) {
        use Input::{Int, Text};
        use loom_runtime::controls::keyboard::{COMMAND, CONTROL};

        install_field_host();
        let mut steps = 0;
        for sequence in recording.replace("\r\n", "\n").trim().split("\n\n") {
            let id = open("state word = \"\"\nTextField(\"Word\", text: $word)");
            assert_eq!(asked(id, &[Int(16), Int(0)])[4] & 1, 1);
            let initial = asked(id, &[Int(17)]);
            let key = |name, flags: u32| asked(id, &[Int(11), Text(name), Text(name), Int(flags.into())]);
            let command = COMMAND | CONTROL;
            for line in sequence.lines() {
                let (step, expected) = line.split_once(" | ").unwrap();
                let reply = match step.split_whitespace().collect::<Vec<_>>().as_slice() {
                    ["mark", word, start, end] => asked(id, &[Int(14), Text(word), Int(start.parse().unwrap()), Int(end.parse().unwrap())]),
                    ["type", word] => asked(id, &[Int(12), Text(word)]),
                    ["unmark"] => asked(id, &[Int(15)]),
                    ["up" | "down"] => asked(id, &[Int(11), Text(step), Input::Null, Int(0)]),
                    ["copy"] => key("c", command),
                    ["cut"] => key("x", command),
                    ["undo"] => key("z", command),
                    ["redo"] => key("z", command | SHIFT),
                    _ => panic!("{step}"),
                };
                let mut payload = reply.strip_prefix(b"LPU1").unwrap();
                let flags = *payload.split_off_first().unwrap();
                assert_eq!(flags & 1, 1, "{step}");
                let copied = if flags & 2 != 0 { text(&mut payload) } else { "-".into() };

                let field = asked(id, &[Int(17)]);
                assert_eq!(&field[..12], &initial[..12], "field identity after {step}");
                let mut data = &field[12..];
                let word = text(&mut data);
                let word = if word.is_empty() { "-" } else { word.as_str() };
                let [secret, anchor, caret, from, to, undo] = [(); 6].map(|_| count(&mut data));
                assert_eq!(secret, 0);
                let caret_frame = data;
                assert_eq!(caret_frame.len(), 32);
                let marked = if [from, to] == [u32::MAX as usize; 2] { "-".into() } else { format!("{from}..{to}") };
                let (expected, _) = expected.rsplit_once(" | ").unwrap();
                assert_eq!(format!("{copied} | {word} | {anchor}..{caret} | {marked} | {undo}"), expected, "{step}");
                steps += 1;
            }
            assert!(crate::free(id));
        }
        assert_eq!(steps, expected_steps);
    }

    #[test]
    fn a_text_without_a_binding_goes_to_the_host_and_comes_back() {
        use loom_runtime::layout::tree::Kind;
        let id = open(
            "state on = true
            state bound = \"\"
            VStack(spacing: 0, alignment: .leading) {
                TextField(\"Name\").frame(width: 100, height: 20).id(\"name\")
                TextField(\"Bound\", text: $bound).frame(width: 100, height: 20).id(\"bound\")
                TextField(\"Nameless\").frame(width: 100, height: 20)
                SearchField(\"Find\").frame(width: 100, height: 20)
                if on { SearchField(\"Late\").frame(width: 100, height: 20).id(\"late\") }
                TextField(\"Word\").secretField(\"word\").frame(width: 100, height: 20).id(\"secret\")
            }",
        );
        let surface = [200, 120, 0, 1, 1, 0, 1, 1].map(Input::Int);
        let send = |event: &[Input<'_>]| {
            let packet = [Input::List(&surface), Input::List(&[]), Input::List(&[Input::Int(0); 3]), Input::List(&[Input::List(event)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE, "{event:?}");
            let data = find::<Vec<u8>>(answer.id).unwrap().to_vec();
            assert!(crate::free(answer.id));
            let mut rest = &data[5..];
            match data[4] & (4 | 128) {
                0 => None,
                4 => Some((count(&mut rest).to_string(), text(&mut rest))),
                _ => Some((text(&mut rest), text(&mut rest))),
            }
        };
        let type_at = |y, letters| {
            send(&[Input::Int(16), Input::Null, Input::Double(30.), Input::Double(y), Input::Int(1), Input::Bool(false)]);
            send(&[Input::Int(12), Input::Text(letters)])
        };
        let shown = || {
            crate::with_page_snapshot(id, |s| {
                let fields = s.session.instances().iter().enumerate().filter(|(_, item)| [Kind::TextField, Kind::SearchField].map(|kind| kind as u8).contains(&item.kind));
                fields.map(|(at, _)| s.layout.content(s.session, at as u32).unwrap().0).collect::<Vec<_>>()
            })
            .unwrap()
        };
        let give = |drafts: &[Input<'_>]| assert!(crate::page::queries::query(id, &[Input::Text("drafts"), Input::List(drafts)]).is_some());
        let pair = |name, text| [Input::Text(name), Input::Text(text)];

        assert_eq!(type_at(10., "Ann"), Some(("name".into(), "Ann".into())));
        assert_eq!(type_at(30., "Bob"), Some(("1".into(), "Bob".into())));
        assert_eq!(type_at(50., "Eve"), None);
        assert_eq!(shown(), ["Ann", "Bob", "Eve", "", "", ""]);

        let way = crate::with_page_snapshot(id, |s| {
            let items = s.session.instances();
            let search = items.iter().find(|item| item.kind == Kind::SearchField as u8).unwrap();
            let root = &items[search.parent.unwrap() as usize];
            [root, search].iter().flat_map(|item| [Input::Int(item.node.0.into()), Input::Int(0), Input::Null]).collect::<Vec<_>>()
        })
        .unwrap();
        let found = [Input::List(&way), Input::Text("found")];
        give(&[Input::List(&pair("name", "Annie")), Input::List(&pair("late", "tea")), Input::List(&pair("bound", "no")), Input::List(&pair("secret", "no")), Input::List(&found)]);
        assert_eq!(shown(), ["Annie", "Bob", "Eve", "found", "tea", ""]);
        give(&[Input::List(&pair("name", ""))]);
        assert_eq!(shown(), ["", "Bob", "Eve", "", "tea", ""]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_transferred_search_draft_must_match_the_current_query() {
        use Input::{Int, List, Null, Text};
        use loom_runtime::layout::tree::Kind;

        for (draft, expected) in [("dog ", "dog "), ("cat ", "dog")] {
            let id = open(r#"state query = "dog"
                VStack { SearchField("Find", text: $query) }"#);
            let (at, way) = crate::with_page_snapshot(id, |s| {
                let items = s.session.instances();
                let at = items.iter().position(|item| item.kind == Kind::SearchField as u8).unwrap();
                let field = &items[at];
                let parent = &items[field.parent.unwrap() as usize];
                let way = [parent, field].into_iter().flat_map(|item| [Int(item.node.0.into()), Int(0), Null]).collect::<Vec<_>>();
                (at, way)
            }).unwrap();
            let transfer = |text: &str| {
                let fields = [List(&[List(&way), Text(text)])];
                assert_eq!(crate::page::queries::query(id, &[Text("drafts"), List(&fields)]), Some(vec![1]));
                crate::with_page_snapshot(id, |s| s.layout.content(s.session, at as u32).unwrap().0)
            };
            assert_eq!(transfer(draft).as_deref(), Some(expected));
            write_state(id, 0, Text(""));
            write_state(id, 0, Text("dog"));
            assert_eq!(transfer(draft).as_deref(), Some("dog"));
            write_state(id, 0, Text("dogs"));
            assert_eq!(transfer("dogs ").as_deref(), Some("dogs "));
            assert_eq!(transfer("dogs  ").as_deref(), Some("dogs  "));
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_draft_reaches_a_field_whose_secret_name_is_empty() {
        use loom_runtime::layout::tree::Kind;
        let id = open(
            "VStack {
                TextField(\"Word\").secretField(\"\").id(\"name\")
                TextField(\"Pass\").secretField(\"word\").id(\"other\")
            }",
        );
        let pair = |name, text| [Input::Text(name), Input::Text(text)];
        assert!(crate::page::queries::query(id, &[Input::Text("drafts"), Input::List(&[Input::List(&pair("name", "Ann")), Input::List(&pair("other", "no"))])]).is_some());
        let shown = crate::with_page_snapshot(id, |s| {
            let fields = s.session.instances().iter().enumerate().filter(|(_, item)| item.kind == Kind::TextField as u8);
            fields.map(|(at, _)| s.layout.content(s.session, at as u32).unwrap().0).collect::<Vec<_>>()
        });
        assert_eq!(shown.unwrap(), ["Ann", ""]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_time_picker_ignores_keycaps_and_marked_digits_between_two_digits() {
        let id = open(
            r#"state time = ["hours": 9, "minutes": 5]
            state log = ""
            TimePicker(time: time).frame(width: 120, height: 30)
                .onChange { time = newValue; log = log + "\(newValue.hours):\(newValue.minutes) " }"#,
        );
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("⓵"));
        assert_eq!(slot(id, 1), "1:5 ");
        for text in ["1\u{fe0f}\u{20e3}", "3\u{301}", "²\u{301}"] {
            assert_eq!(type_field(id, Typed::Text(text)), 0, "typed {text}");
            assert_eq!(type_field(id, Typed::Paste(text)), 0, "pasted {text}");
        }
        type_field(id, Typed::Paste("٧"));
        type_field(id, Typed::Text("4"));
        assert_eq!(slot(id, 1), "1:5 17:5 17:4 ");
        assert!(crate::free(id));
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
        let through_session = hosted(&source(".onChange { time = newValue }"));
        for id in [open(&source(".onChange { time = newValue }")), hosted(&source(".onChange { }")), through_session] {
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
            let edits = if id == through_session {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let event = loom_runtime::session::Event::Set(loom_runtime::model::SlotId(0), time);
                page.with_session(|s| s.step(&[event])).unwrap();
                &[][..]
            } else {
                &set[..]
            };
            for part in [Input::List(&surface), Input::List(&[]), Input::List(edits), Input::List(&[])] {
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

    fn field_list() -> u64 {
        install_field_host();
        test_page(r#"
            state items = map(range(0, 60), row => ["id": row])
            state short = false
            ScrollView {
                List {
                    for item in filter(items, item => !short || item.id != 2) key item.id {
                        HStack(spacing: 8) {
                            Rect().frame(width: 60)
                            TextField("Hint \(item.id)").id("f\(item.id)").frame(width: 120)
                            if item.id == 3 {
                                Rect().frame(width: 40, height: 20).takesFocus(false).onTap { emit("bold", item.id) }
                                Rect().frame(width: 40, height: 20).onTap { emit("send", item.id) }
                            }
                        }.frame(height: 40)
                    }
                }
            }.fillWidth().fillHeight()
        "#)
    }

    fn field_list_input(id: u64, x: f64, y: f64, events: &[Input<'_>]) -> Option<std::sync::Arc<Vec<u8>>> {
        use Input::{Int, Null};

        let surface = [Int(320), Int(240), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
        hosted_input(id, &surface, x, y, events)
    }

    fn hosted_input(id: u64, surface: &[Input<'_>], x: f64, y: f64, events: &[Input<'_>]) -> Option<std::sync::Arc<Vec<u8>>> {
        use Input::{Double, Int, List};

        let packet = [List(surface), List(&[]), List(&[Double(x), Double(y), Int(0)]), List(events)];
        let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
        if answer.state == crate::REFUSED {
            return None;
        }
        assert_eq!(answer.state, crate::DONE, "{events:?}");
        let data = find::<Vec<u8>>(answer.id).unwrap();
        assert!(crate::free(answer.id));
        Some(data)
    }

    fn click_row(id: u64, y: f64) {
        use Input::{Bool, Double, Int, List, Null};

        let (x, row_y) = (Double(180.), Double(y));
        field_list_input(id, 180., y, &[List(&[Int(0), x, row_y, Int(1)])]).unwrap();
        field_list_input(id, 0., 0., &[List(&[Int(16), Null, x, row_y, Int(1), Bool(false)])]).unwrap();
        field_list_input(id, 180., y, &[List(&[Int(1), x, row_y, Null, Bool(true)])]).unwrap();
    }

    fn type_in_row(id: u64, letters: &str) {
        use Input::{Int, List, Text};

        for letter in loom_strings::characters(letters) {
            assert_eq!(field_list_input(id, 0., 0., &[List(&[Int(12), Text(letter)])]).unwrap()[4] & 1, 1);
        }
    }

    fn check_row(id: u64, name: &str, word: &str, selection: std::ops::Range<usize>) {
        use Input::{Int, List};

        let field = field_list_input(id, 0., 0., &[List(&[Int(17)])]).unwrap();
        let mut data = field.strip_prefix(b"LPU1").unwrap();
        let identity = u64::from_le_bytes(*data.split_off(..8).unwrap().first_chunk().unwrap());
        crate::with_page_snapshot(id, |s| {
            let (at, active) = s.layout.focused_field().unwrap();
            assert_eq!(active.identity.0, identity, "{name}");
            let element = s.layout.element(at as usize).unwrap();
            assert_eq!(s.layout.id(s.session, element), name);
            let frame = s.layout.shifted_frame(element);
            assert!(frame.y >= 0. && frame.y + frame.height <= 240., "{name} {frame:?}");
        }).unwrap();
        assert_eq!(text(&mut data), word, "{name}");
        let [secret, anchor, caret] = [(); 3].map(|_| count(&mut data));
        assert_eq!(secret, 0);
        assert_eq!(anchor..caret, selection, "{name}");
    }

    #[test]
    fn clicks_after_scrolling_reach_the_same_fields_as_in_swift() {
        use Input::{Bool, Double, Int, List, Null};

        let id = field_list();
        let p = Double(100.);
        for (dy, y, name, word) in [(-410., 50., "f11", "ab"), (-1000., 110., "f38", "cd"), (1410., 60., "f1", "e")] {
            let wheel = [Int(3), p, p, Double(0.), Double(dy), Int(0), Int(0), Bool(true), Int(0), Bool(false)];
            let reply = field_list_input(id, 100., 100., &[List(&[Int(9), Bool(false), Bool(false)]), List(&wheel)]).unwrap();
            let mut changes = &reply[5..];
            let looks = count(&mut changes);
            assert!(changes.len() > 5 * looks, "the list did not move by {dy}");
            field_list_input(id, 100., 100., &[List(&[Int(2), p, p, Null, Bool(true)])]).unwrap();
            click_row(id, y);
            check_row(id, name, "", 0..0);
            type_in_row(id, word);
            let end = word.encode_utf16().count();
            check_row(id, name, word, end..end);
        }
        assert!(crate::free(id));
    }

    const FOLLOWED_OFFSET: &str = r#"
        state y = 0
        state taps = ""
        state name = ""
        ScrollView(offset: $y) {
            List(spacing: 0) { for i in range(60) key i { Rect().frame(width: 200, height: 40).onTap { taps += str(i) + " " } } }
        }.frame(width: 200, height: 160).onChange(of: round(y)) { emit("moved", newValue) }.onChange(of: name) { emit("named", oldValue, newValue) }
    "#;

    fn requested(id: u64, command: &[Input<'_>]) -> Vec<u8> {
        let answer = crate::page::step(id, Some(&[b"LPS1LPI1", &written(command)[..]].concat()), Output::Advance);
        assert_eq!(answer.state, crate::DONE, "{command:?}");
        let data = find::<Vec<u8>>(answer.id).unwrap().to_vec();
        assert!(crate::free(answer.id));
        data
    }

    fn slot(id: u64, at: i64) -> String {
        value(&mut &requested(id, &[Input::Text("read"), Input::Int(at)])[..])
    }

    fn says(reply: &[u8], word: &str) -> usize {
        reply.windows(word.len()).filter(|part| *part == word.as_bytes()).count()
    }

    fn small_surface(now: f64) -> [Input<'static>; 8] {
        use Input::{Double, Int, Null};
        [Int(200), Int(160), Double(now), Int(1), Int(1), Int(0), Null, Int(1)]
    }

    fn reported(id: u64, now: f64, events: &[Input<'_>]) -> Vec<u8> {
        use Input::{Bool, Int, List};
        let mut surface = small_surface(now);
        surface[5] = Int(4096);
        let packet = [List(&surface), List(&[]), List(&[Int(100), Int(80), Int(0), Bool(true)]), List(events)];
        let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
        assert_eq!(answer.state, crate::DONE, "{events:?}");
        let data = find::<Vec<u8>>(answer.id).unwrap().to_vec();
        assert!(crate::free(answer.id));
        data
    }

    #[test]
    fn a_direct_mac_page_turns_by_its_keys_and_leaves_the_arrows_to_the_window() {
        use Input::{Bool, Int, List, Text};

        for (flags, arrows) in [(4096, true), (4096 | 1 << 25, false)] {
            let id = hosted(FOLLOWED_OFFSET);
            let now = std::cell::Cell::new(0.);
            let surface = || {
                now.set(now.get() + 0.1);
                let mut surface = small_surface(now.get());
                surface[5] = Int(flags);
                surface
            };
            requested(id, &[Text("render"), List(&surface()), List(&[])]);
            requested(id, &[Text("projectChanges"), List(&[])]);
            let press = |key: &[Input<'_>]| {
                let packet = [List(&surface()), List(&[]), List(&[Int(0), Int(0), Int(0), Bool(true)]), List(&[List(&[&[Int(4)], key].concat())])];
                let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
                assert_eq!(answer.state, crate::DONE, "{key:?}");
                let taken = find::<Vec<u8>>(answer.id).unwrap()[4] & 1 != 0;
                assert!(crate::free(answer.id));
                requested(id, &[Text("render"), List(&surface()), List(&[])]);
                (taken, slot(id, 0).parse::<f64>().unwrap())
            };
            let (taken, page) = press(&[Text("pageDown"), Bool(true), Bool(false)]);
            assert!(taken && page > 40., "{page}");
            assert_eq!(press(&[Text("space"), Bool(true), Bool(false)]), (true, page * 2.));
            assert_eq!(press(&[Text("space"), Bool(true), Bool(true)]), (true, page));
            assert_eq!(press(&[Text("pageUp"), Bool(true), Bool(true)]), (true, 0.));
            let step = if arrows { 40. } else { 0. };
            assert_eq!(press(&[Text("down"), Bool(true), Bool(false)]), (arrows, step));
            for key in ["return", "delete", "left"] {
                assert_eq!(press(&[Text(key), Bool(false), Bool(false)]), (false, step), "{key}");
            }
            reported(id, now.get(), &[List(&[Int(5), Bool(true)])]);
            for (key, held, taps) in [("return", false, "0 "), ("return", true, "0 0 "), ("space", false, "0 0 0 "), ("space", true, "0 0 0 ")] {
                assert_eq!(press(&[Text(key), Bool(held), Bool(false)]), (!arrows || held && key == "space", 0.), "{key}");
                assert_eq!(slot(id, 1), taps, "{key}");
            }
            assert_eq!(press(&[Text("pageDown"), Bool(true), Bool(false)]).0, arrows);
            press(&[Text("space"), Bool(false), Bool(false)]);
            assert_eq!(slot(id, 1).len(), "0 0 0 0 ".len());
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_shown_rectangle_stops_following_a_name_that_becomes_ambiguous() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(r#"state doubled = false
            VStack(alignment: .leading, spacing: 0) {
                Rect().frame(width: 60, height: 40).id("tab").onTap { doubled = true }.onHover { emit("hover", hovering) }
                if doubled { Rect().frame(width: 20, height: 10).id("tab") }
                Spacer()
            }.fillWidth().fillHeight()"#);
        let rect = || crate::page::queries::query(id, &[Text("rect"), Text("tab"), Bool(false), Null, Double(0.)]);
        let present = || assert!(crate::page_presented(id, crate::with_page_snapshot(id, |s| s.revision).unwrap()));
        reported(id, 1., &[List(&[Int(2), Int(150), Int(20), Null, Bool(false)])]);
        present();
        assert!(rect().is_some());
        reported(id, 2., &[List(&[Int(0), Int(20), Int(20), Int(1)])]);
        reported(id, 2.1, &[List(&[Int(1), Int(20), Int(20), Null, Bool(false)])]);
        present();
        reported(id, 3., &[List(&[Int(2), Int(20), Int(20), Null, Bool(false)])]);
        assert!(rect().is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn a_click_finds_its_row_before_the_hover_is_drawn() {
        use Input::{Bool, Int, List, Null, Text};
        let id = hosted(r#"ScrollView { List(spacing: 0) {
            for i in range(9) key i { Rect().frame(height: 40).fillWidth().onHover { emit("hover", hovering) }.id("m" + str(i)) }
        } }.fillWidth().fillHeight().id("rows")"#);
        let ask = |name, args: &[Input<'_>]| crate::page::queries::query(id, &[&[Text(name), Text("rows")], args].concat());
        let click = |scroll| {
            let row = ask("renderedRows", &[scroll, Int(0), Int(20), Int(60)])?;
            let place = ask("motionRow", &[Int(1), Text("m1"), scroll, Int(0)])?;
            let parts = ask("motionRow", &[Int(1), Text("m1"), scroll, Int(0), Text("frames")])?;
            let target = ask("motionRow", &[Int(1), Text("m1"), scroll, Int(0), Text("target")])?;
            Some((row, place, parts, target[8..].to_vec()))
        };
        let (scroll, named) = crate::with_page_snapshot(id, |s| s.layout.unique_instance(s.session, "rows", None).unwrap()).map(|at| (Int(at[0].unwrap().into()), [Text("motionRow"), Text("m1"), Null])).unwrap();
        let revision = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let hover = |now, y| { reported(id, now, &[List(&[Int(2), Int(20), Int(y), Null, Bool(false)])]); };
        hover(1., 20);
        assert_eq!(click(Null), None);
        let shown = revision();
        assert!(crate::page_presented(id, shown));
        let found = click(Null).unwrap();
        assert_eq!(found.0[4..8], 1_u32.to_le_bytes());
        assert_eq!(click(scroll), Some(found.clone()));
        hover(2., 60);
        assert_ne!(revision(), shown);
        assert_eq!(click(Null), Some(found.clone()));
        assert!(crate::page::queries::query(id, &named).is_some());
        assert_eq!(click(scroll), None);
        assert!(crate::page_presented(id, revision()));
        assert_eq!(click(scroll), Some(found));
        assert!(crate::free(id));
    }

    #[test]
    fn a_window_opens_at_its_button_before_the_hover_is_drawn() {
        use Input::{Bool, Int, List, Null, Text};
        let id = hosted(r##"state over = false
            ScrollView {
                Rect().fill(over ? "#ff0000" : "#00ff00").frame(width: 40, height: 40)
                    .onHover { over = hovering; emit("open") }.onTap { emit("open") }.id("emoji")
                Rect().frame(width: 40, height: 200)
            }.fillWidth().fillHeight().id("page")"##);
        let anchor = |scroll, scope| crate::page::queries::query(id, &[Text("popoverAnchor"), Text("emoji"), scroll, Int(0), scope]);
        let revision = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        assert_eq!(anchor(Null, Null), None);
        let shown = revision();
        assert!(crate::page_presented(id, shown));
        let found = anchor(Null, Null).unwrap();
        let [page, button] = [0, 8].map(|at| Int(i64::from_le_bytes(found[at..at + 8].try_into().unwrap())));
        let (held, scroll) = (List(&[page, button]), Int(crate::with_page_snapshot(id, |s| s.layout.unique_instance(s.session, "page", None).unwrap()[0]).unwrap().unwrap().into()));
        assert_eq!(anchor(scroll, held), Some(found.clone()));
        reported(id, 1., &[List(&[Int(2), Int(20), Int(20), Null, Bool(false)])]);
        assert_ne!(revision(), shown);
        assert_eq!([anchor(Null, Null), anchor(Null, held)], [Some(found.clone()), Some(found.clone())]);
        assert_eq!([anchor(scroll, Null), anchor(scroll, held)], [None, None]);
        assert!(crate::page_presented(id, revision()));
        assert_eq!(anchor(scroll, held), Some(found));
        assert!(crate::free(id));
    }

    #[test]
    fn a_rect_stays_the_shown_one_until_the_next_frame_and_no_longer() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(r#"state step = 0
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 0) {
                    Rect().frame(width: 60, height: 40).onHover { emit("hoverTab", hovering) }.onTap { step += 1 }
                    if step > 0 { Rect().frame(width: 20, height: 40) }
                }.id("tabs")
                if step == 0 { Rect().frame(width: 30, height: 10).id("badge").transition("opacity") }
                Rect().frame(width: 40, height: 10).id(step < 2 ? "name" : "old")
                Rect().frame(width: 50, height: 10).id(step < 2 ? "other" : "name")
                Rect().frame(width: 200, height: 40).hidden(step > 0).id("veil")
                Spacer()
            }.fillWidth().fillHeight()"#);
        let rect = |name, skips_hidden| crate::page::queries::query(id, &[Text("rect"), Text(name), Bool(skips_hidden), Null, Double(0.)])
            .map(|rect| [0, 8, 16].map(|at| f64::from_le_bytes(rect[at..at + 8].try_into().unwrap())));
        let all = || (["tabs", "badge", "name", "absent"].map(|name| rect(name, false)), rect("veil", true).is_some());
        let revision = || crate::with_page_snapshot(id, |s| s.revision).unwrap();
        let present = || assert!(crate::page_presented(id, revision()));
        let hover = |now, x| { reported(id, now, &[List(&[Int(2), Int(x), Int(20), Null, Bool(false)])]); };
        let tap = |now| {
            reported(id, now, &[List(&[Int(0), Int(20), Int(20), Int(1)])]);
            reported(id, now + 0.1, &[List(&[Int(1), Int(20), Int(20), Null, Bool(false)])]);
        };
        hover(1., 150);
        assert_eq!(all(), ([None; 4], false));
        present();
        let first = ([Some([0., 0., 60.]), Some([0., 40., 30.]), Some([0., 50., 40.]), None], true);
        assert_eq!(all(), first);
        let shown = revision();
        hover(2., 20);
        assert_ne!(revision(), shown);
        assert_eq!(all(), first);
        present();
        assert_eq!(all(), first);

        tap(3.);
        assert_eq!(all(), first);
        present();
        hover(4., 150);
        let second = ([Some([0., 0., 80.]), None, Some([0., 40., 40.]), None], false);
        assert_eq!(all(), second);
        present();
        assert_eq!(all(), second);

        tap(5.);
        assert_eq!(all(), second);
        present();
        hover(6., 150);
        assert_eq!(all().0[2], Some([0., 50., 50.]));
        present();
        assert_eq!(all().0[2], Some([0., 50., 50.]));
        assert!(crate::free(id));
    }

    #[test]
    fn a_moved_offset_runs_its_change_handler_in_the_same_answer() {
        use Input::{Bool, Double, Int, List, Text};

        let id = hosted(FOLLOWED_OFFSET);
        let draw = |now: f64| requested(id, &[Text("render"), List(&small_surface(now)), List(&[])]);
        requested(id, &[Text("projectChanges"), List(&[])]);
        draw(0.);
        let wheel = |dy: f64, precise: bool| [Int(3), Int(100), Int(80), Int(0), Double(dy), Int(0), Int(0), Bool(precise), Int(0), Bool(false)];
        let reply = reported(id, 0.1, &[List(&[Int(9), Bool(false), Bool(false)]), List(&wheel(-40., true))]);
        assert_eq!((says(&reply, "moved"), slot(id, 0)), (1, "40".to_owned()));

        let mut now = 0.2;
        let mut y = slot(id, 0);
        let mut moved = std::collections::BTreeMap::new();
        let mut follow = |what: &str, reply: Vec<u8>| {
            let next = slot(id, 0);
            let rounds = |y: &str| y.parse::<f64>().unwrap().round();
            assert_eq!(says(&reply, "moved"), usize::from(rounds(&y) != rounds(&next)), "{what} from {y} to {next}");
            moved.insert(what.to_owned(), y != next || moved.contains_key(what) && moved[what]);
            y = next;
        };
        follow("roll", reported(id, now, &[List(&[Int(9), Bool(true), Bool(false)]), List(&wheel(-3., false))]));
        for _ in 0..30 {
            now += 1. / 60.;
            follow("roll", reported(id, now, &[List(&[Int(10)])]));
        }
        for key in ["pagedown", "end", "home"] {
            now += 1.;
            follow(key, reported(id, now, &[List(&[Int(4), Text(key), Bool(false)])]));
            for _ in 0..40 {
                now += 1. / 60.;
                follow(key, draw(now));
            }
        }
        for _ in 0..8 {
            now += 1.;
            follow("tab", reported(id, now, &[List(&[Int(5), Bool(true)]), List(&[Int(19)])]));
            for _ in 0..40 {
                now += 1. / 60.;
                follow("tab", draw(now));
            }
        }
        assert_eq!(moved.len(), 5);
        assert!(moved.values().all(|moved| *moved), "{moved:?}");
        let name = |name| requested(id, &[Text("send"), Double(now), List(&[Int(0), Int(2), Text(name)])]);
        assert_eq!(says(&name("a"), "named"), 0);
        assert_eq!(says(&name("b"), "named"), 0);
        assert_eq!(says(&requested(id, &[Text("projectChanges"), List(&[])]), "named"), 1);
        assert!(crate::free(id));
    }

    #[test]
    fn a_press_keeps_its_row_while_the_host_projects_and_places_older_rows() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let id = hosted(FOLLOWED_OFFSET);
        requested(id, &[Text("projectChanges"), List(&[])]);
        requested(id, &[Text("render"), List(&small_surface(0.)), List(&[])]);
        let node = crate::with_page_snapshot(id, |s| {
            s.session.instances().iter().find(|item| s.session.lazy_rows(item.identity).is_some()).unwrap().node.0
        }).unwrap();
        let mut taps = String::new();
        for (step, (distance, row)) in [(-40., 1), (-1000., 26), (700., 9)].into_iter().enumerate() {
            let now = step as f64 + 1.;
            let wheel = [Int(3), Int(100), Int(80), Int(0), Double(distance), Int(0), Int(0), Bool(true), Int(0), Bool(false)];
            reported(id, now, &[List(&[Int(9), Bool(false), Bool(false)]), List(&wheel)]);
            for old in [&[][..], &[Int(0)], &[Int(0), Int(1), Int(2), Int(3)]] {
                let project = || requested(id, &[Text("projectChanges"), List(&[List(&[Int(node.into()), List(old)])])]);
                reported(id, now, &[List(&[Int(0), Int(20), Int(20), Int(1)])]);
                project();
                let options = [Bool(true), Bool(true), Bool(true), Int(250), Int(16384), Int(64), Bool(true), List(&[])];
                requested(id, &[Text("place"), List(&small_surface(now)), List(&options), List(&[]), List(&[]), Bool(true), Int(0), Null]);
                project();
                reported(id, now, &[List(&[Int(1), Int(20), Int(20), Null, Bool(false)])]);
                taps += &format!("{row} ");
                assert_eq!(slot(id, 1), taps, "{old:?}");
            }
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_page_that_the_host_places_has_the_time_of_the_placement() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let id = hosted("Rect()");
        requested(id, &[Text("projectChanges"), List(&[])]);
        for now in [3., 5.] {
            let options = [Bool(true), Bool(true), Bool(true), Double(250.), Int(16384), Int(64), Bool(true), List(&[])];
            requested(id, &[Text("place"), List(&small_surface(now)), List(&options), List(&[]), List(&[]), Bool(true), Int(0), Null]);
            assert_eq!(find::<PageHandle>(id).unwrap().lock().unwrap().as_ref().unwrap().surface.now, now);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn a_wheel_turn_stays_when_the_host_places_with_the_offset_it_was_told_before_it() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let id = hosted(FOLLOWED_OFFSET);
        requested(id, &[Text("projectChanges"), List(&[])]);
        requested(id, &[Text("render"), List(&small_surface(0.)), List(&[])]);
        let (node, list) = crate::with_page_snapshot(id, |s| {
            s.session.instances().iter().find(|item| item.kind == 12).map(|item| (i64::from(item.node.0), item.identity.0 as i64)).unwrap()
        }).unwrap();
        let place = |now: f64, y: f64| {
            let options = [Bool(true), Bool(true), Bool(true), Int(250), Int(16384), Int(64), Bool(true), List(&[])];
            let known = [Int(node), Int(list), Double(0.), Double(y), Int(0), Int(0), Double(0.), Double(f64::NAN), Bool(false), Bool(false)];
            requested(id, &[Text("place"), List(&small_surface(now)), List(&options), List(&[List(&known)]), List(&[]), Bool(true), Int(0), Null]);
            crate::with_page_snapshot(id, |s| {
                let at = s.session.instances().iter().position(|item| item.kind == 12).unwrap();
                s.layout.layout.tree.scroll(s.layout.element(at).unwrap()).unwrap().offset.y
            }).unwrap()
        };
        let told = |frames: &str| crate::page::queries::query(id, &[Text(frames)]).unwrap();
        let wheel = |now: f64| {
            let turn = [Int(3), Int(100), Int(80), Int(0), Double(-40.), Int(0), Int(0), Bool(true), Int(0), Bool(false)];
            reported(id, now, &[List(&[Int(9), Bool(false), Bool(false)]), List(&turn)]);
        };
        let mut seen = vec![];
        for (step, frames) in ["placedFrames", "hostFrames"].into_iter().enumerate() {
            let now = 10. * step as f64;
            place(now, 0.);
            told(frames);
            wheel(now + 1.);
            seen.extend([place(now + 2., 0.), place(now + 3., 0.)]);
            told(frames);
            seen.extend([place(now + 4., 0.), place(now + 5., 25.)]);
        }
        assert_eq!(seen, [40., 40., 0., 25., 40., 40., 0., 25.]);
        let at = crate::with_page_snapshot(id, |s| s.session.instances().iter().position(|item| item.kind == 12).unwrap()).unwrap();
        let settle = |now: f64, by: f64| {
            let shift = List(&[Int(at as i64), Double(by), Double(0.)]);
            requested(id, &[Text("render"), List(&small_surface(now)), List(&[shift])]);
            crate::with_page_snapshot(id, |s| s.layout.layout.tree.offset(s.layout.element(at).unwrap()).y).unwrap()
        };
        assert_eq!(settle(16., 25.), 25.);
        assert_eq!(settle(17., 55.), 55.);
        assert!(crate::free(id));
    }

    #[test]
    fn a_new_window_size_runs_its_change_handler_in_the_same_answer() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let id = hosted(r#"
            meta widthState = "wide"
            state wide = 0
            Rect().fillWidth().frame(height: 20).onChange(of: wide > 300) { emit("grown", newValue) }
        "#);
        requested(id, &[Text("projectChanges"), List(&[])]);
        let draw = |width: f64| {
            let surface = [Double(width), Int(160), Int(0), Int(1), Int(1), Int(0), Null, Int(1)];
            says(&requested(id, &[Text("render"), List(&surface), List(&[])]), "grown")
        };
        draw(200.);
        assert_eq!([280., 320., 400., 240.].map(draw), [0, 1, 0, 1]);
        let mut wide = small_surface(1.);
        wide[0] = Int(340);
        let quiet = [List(&wide), List(&[]), List(&[Int(0), Int(0), Int(0)]), List(&[List(&[Int(9), Bool(false), Bool(false)])])];
        let answer = dispatch(id, Some(&[b"LPI1", &written(&quiet)[..]].concat()));
        assert!(answer.state == crate::DONE && crate::free(answer.id));
        let flush = || says(&requested(id, &[Text("projectChanges"), List(&[])]), "grown");
        assert_eq!([flush(), flush()], [1, 0]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_change_measured_by_a_plain_advance_is_told_by_the_next_flush() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let id = hosted(r#"
            state box = [:]
            VStack(spacing: 0) {
                Text(spans: [["host": "msg/1", "gen": 1, "text": "hi"]]).geometry($box).onChange(of: round(box.height)) { emit("grown", newValue) }
            }.frame(width: 200)
        "#);
        let flush = || says(&requested(id, &[Text("projectChanges"), List(&[])]), "grown");
        flush();
        let mut named = small_surface(0.).to_vec();
        named.extend([Null, Null, List(&[]), List(&[Int(0), Bool(false)]), Null, List(&[Text("msg/1")])]);
        requested(id, &[Text("render"), List(&named), List(&[])]);
        flush();
        crate::page::queries::query(id, &[Text("needsHostTexts")]).unwrap();
        let ready = [Text("msg/1"), Int(1), Int(0), Double(120.), Double(77.), Null, Int(1), List(&[])];
        crate::page::queries::query(id, &[Text("hostTextLayouts"), List(&[List(&ready)])]).unwrap();
        let tick = crate::page::step(id, Some(&[&b"LPI0"[..], &1f64.to_le_bytes()].concat()), Output::Advance);
        assert_eq!((tick.state, tick.length), (crate::DONE, 0));
        assert_eq!([flush(), flush()], [1, 0]);
        assert!(crate::free(id));
    }

    #[test]
    fn tab_in_a_list_returns_the_swift_field_and_selection_to_the_window() {
        use Input::{Bool, Int, List};

        let id = field_list();
        let tab = |forward| {
            field_list_input(id, 0., 0., &[List(&[Int(5), Bool(forward)]), List(&[Int(19)])]).unwrap();
            field_list_input(id, 0., 0., &[List(&[Int(15)])]).unwrap();
        };
        click_row(id, 20.);
        type_in_row(id, "a");
        check_row(id, "f0", "a", 1..1);
        tab(false);
        check_row(id, "f59", "", 0..0);
        type_in_row(id, "b");
        check_row(id, "f59", "b", 1..1);
        tab(true);
        check_row(id, "f0", "a", 0..1);
        type_in_row(id, "c");
        check_row(id, "f0", "c", 1..1);
        for name in ["f1", "f2", "f3", "", "", "f4", "f5", "f6"] {
            tab(true);
            if name.is_empty() {
                assert!(field_list_input(id, 0., 0., &[List(&[Int(17)])]).is_none());
            } else {
                check_row(id, name, "", 0..0);
            }
        }
        type_in_row(id, "d");
        check_row(id, "f6", "d", 1..1);
        assert!(crate::free(id));
    }

    #[test]
    fn host_focus_reveals_the_addressed_control_inside_the_insets() {
        reveals_focus_at(20, 58.);
    }

    #[test]
    fn host_focus_shows_the_start_of_a_control_taller_than_the_view() {
        reveals_focus_at(88, 120.);
        reveals_focus_at(150, 120.);
    }

    #[test]
    fn tab_reveal_keeps_a_tall_target_inside_both_scroll_views() {
        use Input::{Bool, Int, List, Null, Text};
        let id = open(r#"ScrollView { VStack(spacing: 0) {
            Rect().frame(height: 100)
            ScrollView { VStack(spacing: 0) {
                Rect().frame(height: 50)
                TextField("Tall").frame(width: 120, height: 200)
                TextField("Next").frame(width: 120, height: 180)
            } }.contentInsets(top: 10, bottom: 10).frame(height: 100).fillWidth()
            Rect().frame(height: 180)
        } }.contentInsets(top: 10, bottom: 10).fillWidth().fillHeight()"#);
        let tab = |forward, from| {
            crate::page::queries::query(id, &[Text("tabStop"), Bool(forward), from]).unwrap()
        };
        let tall = tab(true, Null);
        let last = tab(false, Null);
        assert_eq!(tall.len(), 44);
        let identity = |row: &[u8]| i64::from_le_bytes(row[12..20].try_into().unwrap());
        assert_ne!(identity(&tall), identity(&last));
        assert_eq!(tab(false, Int(identity(&last))), tall);
        assert_eq!(tab(true, Null), tall);

        let index = |at| u32::from_le_bytes(tall[at..at + 4].try_into().unwrap());
        let distance = |at| f64::from_le_bytes(tall[at..at + 8].try_into().unwrap());
        let (inner, outer) = (index(20), index(32));
        assert_eq!((distance(24), distance(36)), (50., 110.));
        let offsets = || crate::with_page_snapshot(id, |s| {
            assert_eq!(s.layout.root(), outer);
            (s.layout.layout.offset(inner).y, s.layout.layout.offset(outer).y)
        }).unwrap();
        assert_eq!(offsets(), (0., 0.));

        let way = crate::with_page_snapshot(id, |s| {
            let items = s.session.instances();
            let mut step = Some(index(8));
            let mut path = Vec::new();
            while let Some(i) = step {
                let item = &items[i as usize];
                path.push([Int(item.node.0 as i64), Int(0), Null]);
                step = item.parent;
            }
            path.into_iter().rev().flatten().collect::<Vec<_>>()
        }).unwrap();
        let surface = [200, 100, 0, 1, 1, 4, 1, 1].map(Int);
        let mut packet = b"LPI1".to_vec();
        packet.extend(written(&[List(&surface), List(&[]), List(&[Int(0); 3]), List(&[List(&[Int(19), List(&way)])])]));
        let answer = dispatch(id, Some(&packet));
        assert_eq!(answer.state, crate::DONE);
        assert!(crate::free(answer.id));
        assert_eq!(offsets(), (50., 110.));
        assert_eq!(tab(true, Null).len(), 20);
        assert!(crate::free(id));
    }

    fn reveals_focus_at(height: i64, expected: f64) {
        use Input::{Int, List, Null};
        let id = open(&format!(r#"ScrollView {{ VStack(spacing: 0) {{
            Rect().frame(height: 120)
            Rect().frame(height: {height}).focusable()
            Rect().frame(height: 180)
        }} }}.contentInsets(bottom: 10).fillWidth().fillHeight()"#));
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
        assert_eq!(send(&way), expected);
        assert_eq!(send(&way), expected);
        assert!(crate::free(id));
    }

    #[test]
    fn the_app_finds_an_input_by_the_name_of_a_view_around_it() {
        let id = open(
            "state last = \"abc\"
            state one = \"1\"
            state two = \"12\"
            VStack(spacing: 0) {
                TextField(\"Off\").id(\"off\").disabled(true).frame(width: 200, height: 30)
                HStack { TextField(\"First\").frame(width: 200, height: 30) }.id(\"row\")
                TextField(\"Last\", text: $last).id(\"last\").frame(width: 200, height: 30)
                TimePicker(time: [\"hours\": 9, \"minutes\": 5]).id(\"time\").frame(width: 200, height: 30)
                CodeField(count: 3, code: $one).id(\"code\").frame(width: 200, height: 40)
                CodeField(count: 2, code: $two).id(\"full\").frame(width: 200, height: 40)
            }",
        );
        let focused = || find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.focused_identity();
        let find_input = |name, found| {
            let handled = asked(id, &[Input::Int(16), Input::Text(name), Input::Int(found)])[4] & 1 != 0;
            (handled, focused())
        };
        let selected = || {
            let live = find::<PageHandle>(id).unwrap();
            let mut live = live.lock().unwrap();
            live.as_mut().unwrap().page.field_edit().map(|edit| (edit.text().to_owned(), edit.selected().to_owned()))
        };
        assert_eq!(find_input("off", 0), (false, None));
        assert_eq!(find_input("gone", 1), (false, None));
        let (is_found, first) = find_input("", 0);
        assert!(is_found && first.is_some());
        assert_eq!(find_input("row", 0), (true, first));
        assert_eq!(find_input("gone", 0), (false, first));
        let last = find_input("last", 0).1;
        assert!(last != first && last.is_some());
        assert_eq!(selected(), Some(("abc".to_owned(), String::new())));
        assert_eq!(find_input("last", 1), (true, last));
        assert_eq!(selected(), Some(("abc".to_owned(), "abc".to_owned())));
        let time = find_input("time", 1).1;
        assert!(time != last && time.is_some());
        assert_eq!(find_input("full", 2), (false, time));
        assert_eq!(find_input("last", 2), (false, time));
        assert!(find_input("code", 2).0);
        let data = asked(id, &[Input::Int(17)]);
        assert_eq!((data.len(), data[44]), (48, 1));
        assert!(crate::free(id));
    }

    #[test]
    fn a_click_between_code_cells_reaches_the_surrounding_tap() {
        use Input::{Bool, Int, List, Null, Text};

        install_field_host();
        let id = hosted(r#"
            state log = ""
            state code = "1"
            VStack(spacing: 0) {
                CodeField(count: 4, code: $code).frame(width: 200, height: 160)
                    .onTap { log += "submit" }
            }.onTap { log += "around" }
        "#);
        let click = |x| {
            reported(id, 1., &[List(&[Int(0), Int(x), Int(80), Int(1)])]);
            reported(id, 1., &[List(&[Int(16), Null, Int(x), Int(80), Int(1), Bool(false)])]);
            reported(id, 1., &[List(&[Int(1), Int(x), Int(80), Null, Bool(false), Int(1)])]);
        };
        click(172);
        reported(id, 1., &[List(&[Int(12), Text("4")])]);
        assert_eq!(field_state(id).0, "");
        assert_eq!(field_state(id).1, "14");
        click(100);
        assert_eq!(field_state(id).0, "around");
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
    fn a_key_that_a_code_field_has_no_use_for_shakes_the_focused_cell() {
        let id = code_field_at_the_second_cell("");
        let shaken = || crate::with_page_snapshot(id, |s| (0..s.session.instances().len()).filter_map(|at| s.layout.element(at)).map(|e| s.layout.shaken_cells(e)).sum::<usize>()).unwrap();
        assert_eq!(shaken(), 0);
        assert!(asked(id, &[Input::Int(11), Input::Int(126), Input::Null, Input::Int(0)])[4] & 64 != 0);
        assert_eq!(shaken(), 1);
        assert_eq!(asked(id, &[Input::Int(11), Input::Int(20), Input::Text("3"), Input::Int(0)])[4] & 65, 0, "a digit comes as text");
        assert!(asked(id, &[Input::Int(11), Input::Int(7), Input::Text("x"), Input::Int(0)])[4] & 64 != 0);
        assert!(crate::free(id));
    }

    #[test]
    fn a_wrong_key_of_a_code_field_beeps_and_return_does_not() {
        let id = open("state code = \"12\"\nVStack { CodeField(count: 4, code: $code).id(\"code\").onTap { code = \"\" } }");
        asked(id, &[Input::Int(16), Input::Text("code"), Input::Int(0)]);
        let beeps = |event: &[Input<'_>]| asked(id, event)[4] & 64 != 0;
        let key = |code| beeps(&[Input::Int(11), Input::Int(code), Input::Null, Input::Int(0)]);
        assert_eq!([key(123), beeps(&[Input::Int(12), Input::Text("x")]), key(36)], [false, true, false]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_locked_code_field_keeps_its_focused_cell() {
        let id = code_field_at_the_second_cell(".onChange { locked = true }");
        asked(id, &[Input::Int(12), Input::Text("3")]);
        let caret = crate::with_page_snapshot(id, |s| (0..s.session.instances().len() as u32).find_map(|at| s.layout.active_code(at).map(|(text, caret)| (text.to_owned(), caret)))).unwrap();
        assert_eq!(caret.map(|(text, _)| text), Some("13".to_owned()), "the lock came with the digit");
        assert!(crate::free(id));
    }

    fn code_field_at_the_second_cell(more: &str) -> u64 {
        let id = open(&format!("state code = \"12\"\nstate locked = false\nVStack(spacing: 0, alignment: .leading) {{ CodeField(count: 3, code: $code).disabled(locked).frame(width: 200, height: 40){more}.onTap {{ }} }}"));
        asked(id, &[Input::Int(12), Input::Text("1")]);
        asked(id, &[Input::Int(16), Input::Null, Input::Int(100), Input::Int(50), Input::Int(1), Input::Bool(false)]);
        assert_eq!(asked(id, &[Input::Int(17)]).len(), 48);
        id
    }

    #[test]
    fn a_code_field_follows_its_focus_when_on_change_inserts_a_sibling() {
        let enter = |start: &str, input: [Input<'_>; 2], trigger: &str| {
            let id = open(&format!(r#"
                state code = "{start}"
                state sent = ""
                state ready = false
                state other = ""
                VStack(spacing: 0) {{
                    if ready {{ CodeField(count: 3, code: $other).frame(width: 200, height: 40).onTap {{ sent = "other" }} }}
                    CodeField(count: 3, code: $code).frame(width: 200, height: 40).id("entry")
                        .onChange {{ if code == "{trigger}" {{ ready = true }} }}
                        .onTap {{ sent += code }}
                }}
            "#));
            type_field(id, Typed::Focus(Some(0), None));
            let focused = || {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let identity = page.focused_identity().unwrap();
                let snapshot = page.snapshot().unwrap();
                let at = snapshot.layout.unique_instance(snapshot.session, "entry", None).unwrap()[0].unwrap();
                assert_eq!(snapshot.session.instances()[at as usize].identity, identity);
                (at, identity)
            };
            let (at, identity) = focused();
            let data = asked(id, &input);
            assert_eq!(focused(), (at + 1, identity));
            let sent = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[1]).unwrap().to_string()).unwrap();
            assert!(crate::free(id));
            (told_things(&data), sent)
        };
        let actual = [
            enter("12", [Input::Int(12), Input::Text("3")], "123"),
            enter("", [Input::Int(13), Input::Text("123")], "123"),
            enter("", [Input::Int(12), Input::Text("123")], "1"),
        ];
        assert_eq!(actual, [
            "1 3 code=123 kind=type, 1 1 123",
            "1 3 code=123 kind=paste, 1 1 123",
            "1 3 code=1 kind=type, 1 3 code=12 kind=type, 1 3 code=123 kind=type, 1 1 123",
        ].map(|reports| (reports.to_string(), "123".to_string())));
    }

    #[test]
    fn a_code_field_checks_the_receiver_and_current_cells_after_on_change() {
        for (style, change, submitted) in [
            (".busy(ready)", "ready = true", ""),
            (".hidden(ready)", "ready = true", ""),
            ("", "ready = true; code = \"\"", ""),
            ("", "ready = true; code = \"7\"", ""),
            ("", "ready = true; code = \"987\"", "987"),
            (".disabled(ready)", "ready = true", "123"),
        ] {
            let id = open(&format!(r#"
                state code = ""
                state sent = ""
                state ready = false
                VStack(spacing: 0) {{
                    if ready {{ Rect().frame(height: 10) }}
                    CodeField(count: 3, code: $code).frame(width: 200, height: 40){style}
                        .onChange {{ {change} }}
                        .onTap {{ sent += code }}
                }}
            "#));
            type_field(id, Typed::Focus(Some(0), None));
            let data = asked(id, &[Input::Int(13), Input::Text("123")]);
            let reports = match submitted {
                "" => "0 3 code=123 kind=paste".to_string(),
                _ => format!("0 3 code=123 kind=paste, 0 1 {submitted}"),
            };
            assert_eq!(told_things(&data), reports, "{style} {change}");
            crate::with_page_snapshot(id, |s| assert_eq!(&*s.session.values().text(s.session.state()[1]).unwrap(), submitted)).unwrap();
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_code_field_does_not_send_reports_to_its_replacement() {
        let id = open(r#"
            state code = ""
            state sent = ""
            state replaced = false
            VStack {
                if replaced {
                    CodeField(count: 3, code: $code).onTap { sent = "replacement" }
                } else {
                    CodeField(count: 3, code: $code).onChange { replaced = true }.onTap { sent = "original" }
                }
            }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        let data = asked(id, &[Input::Int(13), Input::Text("123")]);
        assert_eq!(told_things(&data), "");
        crate::with_page_snapshot(id, |s| assert_eq!(&*s.session.values().text(s.session.state()[1]).unwrap(), "")).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_moved_code_field_stops_taking_digits_when_disabled() {
        let id = open(r#"
            state code = ""
            state locked = false
            state sent = ""
            VStack {
                if locked { Rect().frame(height: 10) }
                CodeField(count: 3, code: $code).disabled(locked)
                    .onChange { locked = true }.onTap { sent += code }
            }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        let data = asked(id, &[Input::Int(12), Input::Text("123")]);
        assert_eq!(told_things(&data), "0 3 code=1 kind=type");
        crate::with_page_snapshot(id, |s| {
            assert_eq!(&*s.session.values().text(s.session.state()[0]).unwrap(), "1");
            assert_eq!(&*s.session.values().text(s.session.state()[2]).unwrap(), "");
        }).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_final_digit_submits_when_on_change_disables_the_code_field() {
        let id = open(r#"
            state code = "12"
            state sent = ""
            state locked = false
            CodeField(count: 3, code: $code).disabled(locked)
                .onChange { locked = true }.onTap { sent += code }
        "#);
        type_field(id, Typed::Focus(Some(0), None));
        let data = asked(id, &[Input::Int(12), Input::Text("3")]);
        assert_eq!(told_things(&data), "0 3 code=123 kind=type, 0 1 123");
        crate::with_page_snapshot(id, |s| assert_eq!(&*s.session.values().text(s.session.state()[1]).unwrap(), "123")).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_code_submit_does_not_reach_a_key_entry_inserted_by_on_tap() {
        for report in [true, false] {
            let id = open(r#"
                state code = ""
                state sent = ""
                state ready = false
                VStack {
                    if ready { Rect().frame(height: 10) }
                    if sent == "" {
                        CodeField(count: 3, code: $code).onChange { ready = true }.onTap { sent += code }
                    } else {
                        KeyEntry(text: "", selection: [0, 0]).onTap { sent += "wrong" }
                    }
                }
            "#);
            type_field(id, Typed::Focus(Some(0), None));
            let paste = [Input::Int(13), Input::Text("123")];
            let data = if report { reported(id, 1., &[Input::List(&paste)]) } else { asked(id, &paste) };
            crate::with_page_snapshot(id, |s| assert_eq!(&*s.session.values().text(s.session.state()[1]).unwrap(), "123")).unwrap();
            assert_eq!(told_things(&data), "");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn pasting_a_code_uses_cells_updated_by_on_change() {
        for (change, expected_reports, expected_sent, expected_cell) in [
            ("code = \"\"", "0 3 code=708 kind=paste", "", 0),
            ("code = \"7\"", "0 3 code=708 kind=paste", "", 1),
            ("code = \"987\"", "0 3 code=708 kind=paste, 0 1 987", "[987]", 2),
        ] {
            let id = open(&format!(
                "state code = \"\"
                state sent = \"\"
                CodeField(count: 3, code: $code)
                    .frame(width: 200, height: 40)
                    .onChange {{ if newValue.kind == \"paste\" {{ {change} }} }}
                    .onTap {{ sent += \"[\" + code + \"]\" }}"
            ));
            type_field(id, Typed::Focus(Some(0), None));
            let data = asked(id, &[Input::Int(13), Input::Text("708")]);
            let sent = crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[1]).unwrap().to_string()).unwrap();
            let cell = find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.code_caret(None).unwrap().0;
            assert_eq!(
                (told_things(&data), sent.as_str(), cell),
                (expected_reports.to_owned(), expected_sent, expected_cell),
                "{change}"
            );
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_busy_code_field_moves_on_tab_and_does_not_send_its_code_again() {
        for [field, around] in [[".busy(busy)", ""], ["", ".busy(busy)"]] {
            let id = open(&format!(
                "state sent = \"\"
                state code = \"\"
                state busy = false
                VStack {{ CodeField(count: 3, code: $code).frame(width: 200, height: 40).onTap {{ sent += \"[\" + code + \"]\"; busy = true }}{field} }}{around}",
            ));
            let after = |input| {
                type_field(id, input);
                let cell = find::<PageHandle>(id).unwrap().lock().unwrap().as_mut().unwrap().page.code_caret(None).unwrap().0;
                (crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_string()).unwrap(), cell)
            };
            let tab = |flags| Typed::Key { code: 48, letter: None, flags };
            type_field(id, Typed::Focus(Some(0), None));
            let steps = [Typed::Text("123"), tab(0), tab(SHIFT), tab(0)].map(after);
            assert_eq!(steps.each_ref().map(|(sent, _)| sent.as_str()), ["[123]"; 4], "{field}{around}");
            assert_eq!(steps.map(|(_, cell)| cell), [2, 0, 2, 0]);
            assert!(crate::free(id));
        }
    }

    #[test]
    fn code_fields_and_time_pickers_type_nothing_in_a_busy_view() {
        let shown = |field: &str, text: &'static str, busy: bool| {
            let id = open(&format!(
                r#"state code = "12"
                state time = 600
                VStack {{ {field} }}.busy({busy})"#,
            ));
            type_field(id, Typed::Focus(Some(0), None));
            text.split_inclusive(|_| true).for_each(|digit| { type_field(id, Typed::Text(digit)); });
            let state = crate::with_page_snapshot(id, |s| [0, 1].map(|slot| s.session.values().text(s.session.state()[slot]).unwrap().to_string())).unwrap();
            assert!(crate::free(id));
            state
        };
        let code = "CodeField(count: 4, code: $code).frame(width: 204, height: 40)";
        let time = "TimePicker(time: time).frame(width: 120, height: 30).onChange { time = newValue }";
        for (field, text) in [(code, "5"), (time, "23")] {
            assert_eq!(shown(field, text, true), ["12", "600"]);
            assert_ne!(shown(field, text, false), ["12", "600"], "{field}");
        }
    }

    #[test]
    fn a_private_code_field_tells_its_document_the_length_and_sends_no_code() {
        let id = open(
            "state told = \"\"
            state sent = \"no\"
            CodeField(count: 2).secretField(\"code\").frame(width: 200, height: 40).onChange { told = \"\\(newValue.kind) \\(newValue.length)\"; if newValue.code != nil { sent = newValue.code } }.onTap { sent = \"yes\" }",
        );
        let told = |input| {
            type_field(id, input);
            crate::with_page_snapshot(id, |s| [0, 1].map(|slot| s.session.values().text(s.session.state()[slot]).unwrap().to_string()).join(", ")).unwrap()
        };
        type_field(id, Typed::Focus(Some(0), None));
        assert_eq!(told(Typed::Text("4")), "type 1, no");
        let delete = Typed::Key { code: 51, letter: None, flags: 0 };
        assert_eq!([delete; 2].map(&told), ["type 1, no", "delete 0, no"]);
        assert_eq!(told(Typed::Paste("71")), "paste 2, yes");
        assert!(crate::free(id));
    }

    #[test]
    fn a_secret_code_reports_one_submission_after_the_document_action() {
        install_field_host();
        let id = open(r#"state taps = 0
            CodeField(count: 2).secretField("code").onTap { taps += 1 }"#);
        type_field(id, Typed::Focus(Some(0), None));
        let enter = |digit| reported(id, 1., &[Input::List(&[Input::Int(12), Input::Text(digit)])]);
        assert_eq!(told_things(&enter("4")), "");
        assert_eq!(told_things(&enter("7")), "0 1 47");
        crate::with_page_snapshot(id, |s| assert_eq!(s.session.values().integer(s.session.state()[0]).unwrap(), 1)).unwrap();
        assert!(crate::free(id));
    }

    #[test]
    fn a_private_code_stops_at_a_change_of_owner_during_input() {
        install_field_host();
        for action in ["onChange", "onTap"] {
            let id = open(&format!(r#"state name = "old"
                CodeField(count: 2).secretField(name).{action} {{ name = "new" }}"#));
            type_field(id, Typed::Focus(Some(0), None));
            let reply = reported(id, 1., &[Input::List(&[Input::Int(12), Input::Text("47")])]);
            assert_eq!(told_things(&reply), "");
            let read = |name| crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text(name)]).map(|data| text(&mut &data[..]));
            assert_eq!(read("old"), None);
            assert_eq!(read("new").as_deref(), Some(""));
            assert!(crate::free(id));
        }
    }

    #[test]
    fn private_field_drafts_leave_with_their_owner() {
        install_field_host();
        for (field, input) in [(r#"TextField("Word").secure()"#, "sample"), ("CodeField(count: 4)", "123")] {
            for (state, next, original, body) in [
                (r#"state name = "held""#, Input::Text("other"), Input::Text("held"), format!(r#"{field}.secretField(name).id("entry")"#)),
                ("state shown = true", Input::Bool(false), Input::Bool(true), format!(r#"VStack {{ if shown {{ {field}.secretField("held").id("entry") }} }}"#)),
            ] {
                let id = open(&format!("{state}\n{body}"));
                let read = |name| crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text(name)]).map(|data| text(&mut &data[..]));
                use loom_runtime::controls::typing::InputTarget;
                let focus = || type_field(id, Typed::Find(InputTarget::Name("entry"), Found::Caret));
                focus();
                type_field(id, Typed::Text(input));
                assert_eq!(read("held").as_deref(), Some(input));
                update_first_slot(id, next);
                assert_eq!(read("held"), None);
                if matches!(next, Input::Text(_)) {
                    assert_eq!(read("other").as_deref(), Some(""));
                }
                update_first_slot(id, original);
                assert_eq!(read("held").as_deref(), Some(""));
                focus();
                type_field(id, Typed::Text("5"));
                assert_eq!(read("held").as_deref(), Some("5"));
                assert!(crate::free(id));
            }
        }
    }

    #[test]
    fn private_field_queries_ignore_public_ids_and_empty_names() {
        let id = open(r#"state word = "page"
            VStack {
                TextField("Ordinary").id("first")
                TextField("Empty").secretField("")
                TextField("First").secretField("first")
                CodeField(count: 4).secretField("second")
                TextField("Owned", text: $word).id("bound")
            }"#);
        let read = |name| crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text(name)]).map(|data| text(&mut &data[..]));
        let write = |name, value| crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text(name), Input::Text(value)]).unwrap();
        assert_eq!(read(""), None);
        assert_eq!(write("", "ignored"), [0]);
        assert_eq!(write("first", "sample"), [1]);
        assert_eq!(write("second", "١2a345"), [1]);
        assert_eq!(write("bound", "ignored"), [0]);
        assert_eq!(read("bound"), None);
        assert_eq!(read("first").as_deref(), Some("sample"));
        assert_eq!(read("second").as_deref(), Some("1234"));
        assert_eq!(write("first", ""), [1]);
        assert_eq!(read("second").as_deref(), Some("1234"));
        assert!(crate::free(id));
    }

    #[test]
    fn a_secure_private_field_shows_its_dots_and_its_placeholder_only_when_empty() {
        use loom_runtime::controls::field_label::FieldLabel;
        install_field_host();
        let id = open(r#"VStack {
            TextField("Password").secure().secretField("held").frame(width: 200, height: 40)
            TextField("Again").secure().secretField("again").frame(width: 200, height: 40)
        }"#);
        let labels = || {
            crate::with_painted_page(id, |s| {
                let labels = s.display.layers.iter().filter_map(|layer| FieldLabel::read(s.layout, s.session, layer).unwrap());
                labels.map(|label| label.text).collect::<Vec<_>>()
            })
            .unwrap()
        };
        assert_eq!(labels(), ["Password", "Again"]);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("pass"));
        assert_eq!(labels(), ["••••", "Again"]);
        type_field(id, Typed::Focus(Some(1), None));
        assert_eq!(labels(), ["••••", "Again"]);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Select([4, 4]));
        type_field(id, Typed::Text("e"));
        assert_eq!(labels(), ["•••••", "Again"]);
        let cleared = crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text("held"), Input::Text("")]);
        assert_eq!(cleared.unwrap(), [1]);
        type_field(id, Typed::Focus(None, None));
        assert_eq!(labels(), ["Password", "Again"]);
        assert!(crate::free(id));
    }

    #[test]
    fn a_private_field_without_dots_shows_what_is_typed_between_its_prefix_and_suffix() {
        use loom_runtime::controls::field_label::FieldLabel;
        install_field_host();
        let id = open(r#"VStack {
            TextField("Code").secretField("code").frame(width: 200, height: 40)
            TextField("Name").secretField("name").prefix("p/").suffix("bot").frame(width: 200, height: 40)
        }"#);
        let labels = || {
            crate::with_painted_page(id, |s| {
                let labels = s.display.layers.iter().filter_map(|layer| FieldLabel::read(s.layout, s.session, layer).unwrap());
                labels.map(|label| label.text).collect::<Vec<_>>()
            })
            .unwrap()
        };
        assert_eq!(labels(), ["Code", "p/bot"]);
        type_field(id, Typed::Focus(Some(0), None));
        type_field(id, Typed::Text("4821"));
        assert_eq!(labels(), ["4821", "p/bot"]);
        type_field(id, Typed::Focus(Some(1), None));
        assert_eq!(labels(), ["4821", "p/bot"]);
        type_field(id, Typed::Text("loom"));
        assert_eq!(labels(), ["4821", "p/loombot"]);
        type_field(id, Typed::Focus(None, None));
        assert_eq!(labels(), ["4821", "p/loombot"]);
        let cleared = crate::page::queries::query(id, &[Input::Text("secretField"), Input::Text("code"), Input::Text("")]);
        assert_eq!(cleared.unwrap(), [1]);
        assert_eq!(labels(), ["Code", "p/loombot"]);
        assert!(crate::free(id));
    }

    #[test]
    fn the_app_reads_and_clears_a_private_field_by_its_name() {
        install_field_host();
        for (field, typed, next) in [("CodeField(count: 2)", "47", "4"), ("TextField(\"Password\").secure()", "pass", "s")] {
            let id = open(&format!(
                "state told = 0
                {field}.secretField(\"held\").frame(width: 200, height: 40).id(\"field\").onChange {{ told += 1 }}"
            ));
            let query = |parts: &[Input<'_>]| crate::page::queries::query(id, parts);
            let read = || query(&[Input::Text("secretField"), Input::Text("held")]).map(|data| text(&mut &data[..])).unwrap();
            let write = |value| query(&[Input::Text("secretField"), Input::Text("held"), Input::Text(value)]).unwrap();
            let count = || crate::with_page_snapshot(id, |s| s.session.values().text(s.session.state()[0]).unwrap().to_string()).unwrap();
            type_field(id, Typed::Focus(Some(0), None));
            for letter in typed.chars() {
                type_field(id, Typed::Text(&letter.to_string()));
            }
            assert_eq!(read(), typed);
            let before = count();
            assert_eq!(write(""), [1]);
            assert_eq!(read(), "");
            type_field(id, Typed::Focus(Some(0), None));
            assert_eq!(count(), before);
            type_field(id, Typed::Text(next));
            assert_eq!(read(), next);
            assert!(query(&[Input::Text("secretField"), Input::Text("other")]).is_none());
            assert_eq!(query(&[Input::Text("secretField"), Input::Text("other"), Input::Text("x")]).unwrap(), [0]);
            assert!(crate::free(id));
        }
    }

    #[test]
    fn scroll_keys_follow_the_pointer_and_its_departure_as_in_swift() {
        use Input::{Bool, Double, Int, List, Null, Text};
        use loom_compiler::json::parse;
        use loom_runtime::layout::tree::Kind;
        use std::collections::BTreeMap;

        let fixture = parse(include_str!("../../../../Tests/Fixtures/events/scroll-keys.json")).unwrap();
        let page = fixture.as_record().unwrap().get("page").unwrap().as_record().unwrap();
        let [width, height] = ["width", "height"].map(|side| Double(page.get(side).unwrap().as_double().unwrap()));
        let recording = include_str!("../../../../Tests/Fixtures/events/scroll-keys.txt");
        for (title, count) in [
            ("the list under the pointer takes the keys, and at its end the list around it goes on", 16),
            ("without a pointer the middle of the window decides", 10),
        ] {
            let sequence = recording.split("== ").find(|s| s.lines().next() == Some(title)).unwrap();
            let mut expected = BTreeMap::new();
            let mut id = 0;
            let mut steps = 0;
            let (mut x, mut y) = (Int(0), Int(0));
            for block in sequence.split("\n> ").skip(1) {
                let mut lines = block.trim_end().lines();
                let step = lines.next().unwrap();
                let value = parse(step).unwrap();
                let event = value.as_record().unwrap();
                let number = |name| Double(event.get(name).unwrap().as_double().unwrap());
                let kind = event.get("kind").unwrap().as_str().unwrap();
                if kind == "open" {
                    assert_eq!(steps, 0);
                    let source = event.get("loom").unwrap().as_list().unwrap();
                    id = hosted(&source.iter().map(|line| line.as_str().unwrap()).collect::<Vec<_>>().join("\n"));
                }
                let surface = [width, height, number("at"), Int(1), Int(1), Int(0), Null, Int(0)];
                let packet = |context: &[Input<'_>], controls: &[Input<'_>]| {
                    [b"LPI1", &written(&[List(&surface), List(&[]), List(context), List(controls)])[..]].concat()
                };
                let advance = || {
                    let frame = crate::page::step(id, Some(&packet(&[], &[])), Output::Advance);
                    assert_eq!(frame.state, crate::DONE, "{step}");
                };
                advance();
                let input: &[Input<'_>] = match kind {
                    "open" | "wait" => &[],
                    "move" => {
                        (x, y) = (number("x"), number("y"));
                        &[Int(2), x, y, Null, Bool(false)]
                    }
                    "leave" => &[Int(11)],
                    "key" => &[Int(4), Text(event.get("key").unwrap().as_str().unwrap())],
                    _ => panic!("{step}"),
                };
                if !input.is_empty() {
                    let answer = dispatch(id, Some(&packet(&[x, y, Int(0)], &[List(input)])));
                    assert_eq!(answer.state, crate::DONE, "{step}");
                    assert!(crate::free(answer.id));
                    advance();
                }
                for change in lines {
                    let (name, offset) = change.trim().split_once(' ').unwrap();
                    expected.insert(name.to_owned(), offset.parse::<f64>().unwrap());
                }
                let actual = crate::with_page_snapshot(id, |s| {
                    let tree = &s.layout.layout.tree;
                    (0..s.session.instances().len()).filter_map(|i| s.layout.element(i))
                        .filter(|&e| tree.n(e).kind == Kind::Scroll)
                        .map(|e| (s.layout.id(s.session, e), tree.offset(e).y))
                        .collect::<BTreeMap<_, _>>()
                }).unwrap();
                assert_eq!(actual, expected, "{step}");
                steps += 1;
            }
            assert_eq!(steps, count, "{title}");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn page_down_survives_the_tail_of_a_glide_but_not_a_new_scroll_or_press() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let document = test_document(
            r#"ScrollView {
                VStack(spacing: 0) {
                    Rect().frame(width: 200, height: 40)
                    ScrollView { Rect().frame(width: 200, height: 200) }.frame(width: 200, height: 100)
                    Rect().frame(width: 200, height: 400)
                }
            }.frame(width: 200, height: 200)"#,
        );
        for (y, fresh, notch, tail) in [
            (20, [24., 6.], [24., 40.], [30., 76.]),
            (10, [30., 0.], [64., 0.], [200., 0.]),
        ] {
            let wheel = |dy, phase, momentum, precise| {
                [
                    Int(3),
                    Int(100),
                    Int(y),
                    Int(0),
                    Int(dy),
                    Int(phase),
                    Int(momentum),
                    Bool(precise),
                    Int(0),
                    Bool(false),
                ]
            };
            let play = |last: &[Input<'_>], frame| {
                let id = crate::page::host::tests::hosted_surface(&document, 0, 0);
                let surface = |now| {
                    [
                        Int(200),
                        Int(200),
                        Double(now),
                        Int(1),
                        Int(1),
                        Int(0),
                        Null,
                        Int(0),
                    ]
                };
                let advance = |now| {
                    let packet = [List(&surface(now)), List(&[]), List(&[]), List(&[])];
                    let data = [b"LPI1", &written(&packet)[..]].concat();
                    assert_eq!(
                        crate::page::step(id, Some(&data), Output::Advance).state,
                        crate::DONE
                    );
                };
                let send = |now, event: &[Input<'_>]| {
                    let reply =
                        hosted_input(id, &surface(now), 100., y as f64, &[List(event)]).unwrap();
                    reply.strip_prefix(b"LPU1").unwrap()[0] != 0
                };
                advance(0.);
                send(0., &[Int(2), Int(100), Int(y), Null, Bool(false)]);
                for (now, dy, phase, momentum) in [
                    (0., -9, 0, 0),
                    (0.01, -8, 0, 0),
                    (0.02, 0, 8, 0),
                    (0.04, -7, 0, 4),
                ] {
                    send(now, &wheel(dy, phase, momentum, true));
                    advance(now);
                }
                assert!(send(0.045, &[Int(4), Text("pagedown"), Bool(false)]));
                advance(0.045);
                if frame {
                    advance(0.05);
                }
                send(0.05, last);
                advance(1.55);
                let offsets = wheel_scrolls(id)
                    .into_iter()
                    .map(|row| row[1])
                    .collect::<Vec<_>>();
                assert!(crate::free(id));
                offsets
            };
            assert_eq!(play(&[Int(0), Int(100), Int(y), Int(1)], false), [24., 0.]);
            assert_eq!(play(&wheel(-6, 0, 0, true), false), fresh);
            assert_eq!(play(&wheel(-1, 0, 0, false), false), notch);
            for frame in [false, true] {
                assert_eq!(
                    play(&wheel(-6, 0, 4, true), frame),
                    tail,
                    "y={y}, frame={frame}"
                );
            }
        }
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
        let offscreen = Frame { x: 0., y: 500., width: 100., height: 40. };
        let revealed = Frame { y: 60., ..offscreen };
        let before = (Some(offscreen), None);
        let after = (Some(revealed), Some(revealed));
        for (index, accepted) in [(None, true), (Some(1), true), (Some(2), false), (Some(-1), false)] {
            let id = open("state code = \"\"\nScrollView { VStack(spacing: 0) { Rect().frame(width: 100, height: 500); CodeField(count: 2, code: $code).frame(width: 100, height: 40) } }.frame(width: 100, height: 100)");
            let frames = || {
                let handle = find::<PageHandle>(id).unwrap();
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let view = page.snapshot().unwrap();
                let instance = view.access[1].instance;
                let identity = view.session.instances()[instance as usize].identity;
                let window = Frame { x: 0., y: 0., width: 1000., height: 1000. };
                let mut frame = |clipped| page.spoken_frame(instance, identity, (u32::MAX, 0.), window, clipped, None).unwrap();
                (frame(false), frame(true))
            };
            assert_eq!(frames(), before);
            let packet = index.map_or(b"LPI1\x06\0\0\0\0".to_vec(), one);
            assert_eq!(send_to(id, 1, 12, &packet), accepted);
            assert_eq!(frames(), if accepted { after } else { before }, "{index:?}");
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
    fn disabled_hidden_and_read_only_time_pickers_reject_spoken_edits() {
        for (suffix, edits) in [
            (".disabled(true).onChange { t = newValue }", false),
            (".hidden(true).onChange { t = newValue }", false),
            ("", false),
            (".onChange { t = newValue }", true),
        ] {
            let id = open(&format!("state t = [\"hours\": 9, \"minutes\": 5]\nTimePicker(time: t){suffix}"));
            assert_eq!(act_on(id, 9, 0, Input::Int(1)), edits, "{suffix}");
            assert_eq!(act_on(id, 10, 1, Input::Double(35.)), edits, "{suffix}");
            let time = crate::with_page_snapshot(id, |s| {
                loom_runtime::controls::pickers::TimeValue::read(s.session.values(), s.session.state()[0]).unwrap()
            }).unwrap();
            assert_eq!((time.hours, time.minutes), if edits { (10, 35) } else { (9, 5) }, "{suffix}");
            assert!(crate::free(id));
        }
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

    fn lit(id: u64) -> String {
        crate::with_page_snapshot(id, |s| {
            let Some(at) = s.layout.highlighted() else { return "-".to_owned() };
            s.layout.element(at as usize).map_or("gone".into(), |e| s.layout.id(s.session, e))
        }).unwrap()
    }

    fn rows(options: &str, log: &str) -> u64 {
        hosted(&format!(
            "state rows = [\"a\", \"b\", \"c\"]\nstate log = \"\"\nScrollView {{ VStack(alignment: .leading, spacing: 0) {{ for row in rows key row {{ Text(row).id(row).frame(width: 200, height: 30).hoverColor(\"accent\"){log} }} }}{options} }}.frame(width: 200, height: 160)"
        ))
    }

    fn drawn_at(id: u64, now: f64) -> [Input<'static>; 8] {
        let surface = [Input::Int(200), Input::Int(160), Input::Double(now), Input::Int(1), Input::Int(1), Input::Int(8), Input::Null, Input::Int(1)];
        requested(id, &[Input::Text("render"), Input::List(&surface), Input::List(&[])]);
        surface
    }

    fn send_at(id: u64, now: f64, y: f64, event: &[Input<'_>]) {
        let surface = drawn_at(id, now);
        hosted_input(id, &surface, 20., y, &[Input::List(event)]).unwrap();
    }

    fn move_to(id: u64, now: f64, y: f64) {
        send_at(id, now, y, &[Input::Int(2), Input::Double(20.), Input::Double(y), Input::Null, Input::Bool(false)]);
    }

    fn show(id: u64, rows: &[&str]) {
        let rows: Vec<_> = rows.iter().map(|&row| Input::Text(row)).collect();
        update_first_slot(id, Input::List(&rows));
    }

    #[test]
    fn a_resting_pointer_lights_the_row_that_comes_under_it() {
        for log in ["", ".onHover { log += str(hovering) + row + \",\" }"] {
            for (next, lights) in [(&["n", "a", "b", "c"][..], "a"), (&["b", "c"], "c"), (&["a", "c"], "c"), (&["n", "m", "k"], "m"), (&["a"], "-")] {
                let id = rows("", log);
                move_to(id, 1., 45.);
                assert_eq!(lit(id), "b");
                let heard = slot(id, 1);
                show(id, next);
                drawn_at(id, 2.);
                assert_eq!(lit(id), lights, "{next:?}");
                drawn_at(id, 3.);
                assert_eq!(lit(id), lights, "{next:?}");
                assert_eq!(slot(id, 1), heard);
                assert!(crate::free(id));
            }
        }
    }

    #[test]
    fn a_resting_pointer_follows_rows_that_slide() {
        let id = rows(".animation(.linear(duration: 0.4), value: rows)", "");
        move_to(id, 1., 45.);
        show(id, &["n", "a", "b", "c"]);
        for step in 0..=30 {
            drawn_at(id, 1.1 + f64::from(step) / 60.);
        }
        assert_eq!(lit(id), "a");
        assert!(crate::free(id));
    }

    #[test]
    fn a_pointer_that_left_or_holds_the_button_lights_no_new_row() {
        let id = rows("", "");
        move_to(id, 1., 45.);
        send_at(id, 2., 45., &[Input::Int(2)]);
        show(id, &["n", "a", "b", "c"]);
        drawn_at(id, 3.);
        assert_eq!(lit(id), "-");
        assert!(crate::free(id));

        for held in [vec![], vec![Input::Int(6), Input::Double(20.), Input::Double(15.), Input::Int(3)]] {
            let id = rows("", ".onTap {}");
            move_to(id, 1., 45.);
            send_at(id, 2., 45., &[Input::Int(0), Input::Double(20.), Input::Double(45.), Input::Int(1)]);
            if !held.is_empty() {
                send_at(id, 3., 15., &held);
            }
            show(id, &["a", "c"]);
            drawn_at(id, 4.);
            let kept = lit(id);
            assert_eq!(kept, if held.is_empty() { "-" } else { "a" });
            show(id, &["n", "a", "c"]);
            drawn_at(id, 5.);
            assert_eq!(lit(id), kept);
            send_at(id, 6., 15., &[Input::Int(1), Input::Double(20.), Input::Double(15.), Input::Null, Input::Bool(false)]);
            drawn_at(id, 7.);
            assert_eq!(lit(id), "n");
            show(id, &["a", "c"]);
            drawn_at(id, 8.);
            assert_eq!(lit(id), "a");
            assert!(crate::free(id));
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn fingers_that_rest_on_the_trackpad_keep_a_live_scroll() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(
            r#"
            state live = ""
            on liveScroll(phase) { if phase != "changed" { live += phase + "," } }
            ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight().id("feed")
        "#,
        );
        let surface = |now| [Int(200), Int(200), Double(now), Int(1), Int(1), Int(4096 | 16777216), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface(0.)), List(&[])]);
        let rest = |now| {
            requested(id, &[Text("render"), List(&surface(now)), List(&[])]);
            slot(id, 0)
        };
        let step = |now: f64, dy: f64, phase: i64| {
            let wheel = [Int(3), Double(100.), Double(100.), Double(0.), Double(dy), Int(phase), Int(0), Bool(true), Int(0), Bool(false)];
            let at = surface(now);
            let packet = [List(&at), List(&[]), List(&[Double(100.), Double(100.), Int(0), Bool(true)]), List(&[List(&wheel)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
            slot(id, 0)
        };
        assert_eq!(step(0., 0., 1), "");
        assert_eq!(step(0.1, -20., 4), "began,");
        assert_eq!(rest(1.), "began,");
        assert_eq!(step(2., -20., 4), "began,");
        step(4., 0., 8);
        assert_eq!(rest(4.1), "began,ended,");
        assert!(crate::free(id));
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn a_short_list_tells_the_end_of_a_live_scroll() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(
            r#"
            state live = ""
            on liveScroll(phase) { if phase != "changed" { live += phase + "," } }
            ScrollView { Rect().frame(width: 200, height: 100) }.fillWidth().fillHeight().id("feed")
        "#,
        );
        let surface = |now| [Int(200), Int(200), Double(now), Int(1), Int(1), Int(4096 | 16777216), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface(0.)), List(&[])]);
        let rest = |now| {
            requested(id, &[Text("render"), List(&surface(now)), List(&[])]);
            slot(id, 0)
        };
        let step = |now: f64, dy: f64, phase: i64| {
            let wheel = [Int(3), Double(100.), Double(100.), Double(0.), Double(dy), Int(phase), Int(0), Bool(true), Int(0), Bool(false)];
            let at = surface(now);
            let packet = [List(&at), List(&[]), List(&[Double(100.), Double(100.), Int(0), Bool(true)]), List(&[List(&wheel)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            let changed = find::<Vec<u8>>(answer.id).unwrap().len() > 13;
            assert!(crate::free(answer.id));
            (slot(id, 0), changed)
        };
        assert_eq!(step(0., 0., 1).0, "");
        assert_eq!(step(0.1, 20., 4).0, "began,");
        assert_eq!(rest(1.), "began,");
        assert_eq!(step(2., 20., 4).0, "began,");
        assert!(step(4., 0., 8).1);
        for frame in 1..60 { rest(4. + f64::from(frame) / 60.); }
        assert_eq!(rest(5.1), "began,ended,");
        assert!(crate::free(id));
    }

    #[test]
    fn a_bar_a_host_drags_is_a_live_scroll() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(
            r#"
            state live = ""
            on liveScroll(phase, y, id) { live += phase + ":" + str(round(y)) + "," }
            ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight().id("feed")
        "#,
        );
        let surface = [Int(200), Int(200), Double(0.), Int(1), Int(1), Int(4096), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface), List(&[])]);
        let send = |y: f64, event: &[Input<'_>]| {
            let packet = [List(&surface), List(&[]), List(&[Double(195.), Double(y), Int(0), Bool(true)]), List(&[List(event)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
        };
        let (x, top, low) = (Double(195.), Double(10.), Double(60.));
        for (press, end) in [
            (&[Int(28), x, top][..], &[Int(1), x, low, Null, Bool(false)][..]),
            (&[Int(0), x, top, Int(1)], &[Int(7)]),
        ] {
            let before = slot(id, 0);
            send(10., press);
            assert_eq!(slot(id, 0), before);
            send(60., &[Int(6), x, low, Int(3)]);
            let moved = slot(id, 0)[before.len()..].to_owned();
            let y = moved.strip_prefix("began:0,changed:").and_then(|y| y.strip_suffix(',')).unwrap().to_owned();
            assert!(y.parse::<f64>().unwrap() > 200.);
            send(60., &[Int(6), x, top, Int(3)]);
            send(10., end);
            assert_eq!(slot(id, 0), format!("{before}began:0,changed:{y},changed:0,ended:0,"));
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_live_scroll_reports_and_ends_on_cancel_scroll_and_host_window_input_flag() {
        use Input::{Bool, Double, Int, List, Null, Text};

        let source = r#"
            state live = ""
            state inputs = ""
            state taps = 0
            on liveScroll(phase, y, id) { live += phase + ":" + str(y) + "," }
            on windowInput(kind, dx, dy, phase, precise, over, momentum) { inputs += kind + ":" + phase + "," }
            ScrollView {
                VStack(spacing: 0) {
                    Rect().frame(width: 200, height: 100).onTap { taps += 1 }
                    Rect().frame(width: 200, height: 900)
                }
            }.fillWidth().fillHeight().id("feed")
        "#;
        let send = |id: u64, surface: &[Input<'_>], x: f64, y: f64, events: &[Input<'_>]| {
            let packet = [List(surface), List(&[]), List(&[Double(x), Double(y), Int(0), Bool(true)]), List(events)];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
        };

        let id = hosted(source);
        let surface_at = |now: f64, flags: i64| {
            [Int(200), Int(200), Double(now), Int(1), Int(1), Int(flags), Null, Int(1)]
        };
        let host_flags = 4096 | 16777216;
        let s0 = surface_at(0., host_flags);
        requested(id, &[Text("render"), List(&s0), List(&[])]);

        send(id, &s0, 50., 50., &[List(&[Int(0), Double(50.), Double(50.), Int(1)])]);
        send(id, &s0, 50., 50., &[List(&[Int(1), Double(50.), Double(50.), Null, Bool(false)])]);
        assert_eq!(slot(id, 2), "1");
        assert_eq!(slot(id, 1), "");

        let wheel = [Int(3), Double(100.), Double(100.), Double(0.), Double(-1.), Int(0), Int(0), Bool(false), Int(0), Bool(false)];
        send(id, &s0, 100., 100., &[List(&wheel)]);
        assert_eq!(slot(id, 0), "began:0,changed:40,");
        assert_eq!(slot(id, 1), "");

        let s1 = surface_at(0.125, host_flags);
        requested(id, &[Text("render"), List(&s1), List(&[])]);
        assert_eq!(slot(id, 0), "began:0,changed:40,ended:40,");
        assert_eq!(slot(id, 1), "");

        let s2 = surface_at(0.5, host_flags);
        let precise = [Int(3), Double(100.), Double(100.), Double(0.), Double(-20.), Int(0), Int(0), Bool(true), Int(0), Bool(false)];
        send(id, &s2, 100., 100., &[List(&precise)]);
        assert_eq!(slot(id, 0), "began:0,changed:40,ended:40,began:40,changed:60,");
        send(id, &s2, 0., 0., &[List(&[Int(27)])]);
        assert_eq!(slot(id, 0), "began:0,changed:40,ended:40,began:40,changed:60,ended:60,");
        assert_eq!(slot(id, 1), "");
        assert!(crate::free(id));

        let standalone = hosted(source);
        let a0 = surface_at(0., 4096);
        requested(standalone, &[Text("render"), List(&a0), List(&[])]);
        send(standalone, &a0, 50., 50., &[List(&[Int(0), Double(50.), Double(50.), Int(1)])]);
        send(standalone, &a0, 100., 100., &[List(&precise)]);
        send(standalone, &a0, 0., 0., &[List(&[Int(27)])]);
        assert_eq!(slot(standalone, 1), "press:,scroll:began,scroll:cancelled,");
        assert_eq!(slot(standalone, 0), "began:0,changed:20,ended:20,");
        assert!(crate::free(standalone));
    }

    #[test]
    fn a_led_page_marks_the_wheel_that_turns_a_list_or_a_pager() {
        use Input::{Bool, Double, Int, List, Null};
        let cases = [
            ("ScrollView { Rect().frame(width: 200, height: 1000) }", 0., -20., &[0][..], true),
            ("ScrollView { Rect().frame(width: 200, height: 1000) }", 0., 20., &[0][..], false),
            ("ScrollView(.horizontal) { Rect().frame(width: 900, height: 200) }", -20., 0., &[0][..], false),
            ("state page = 0\nPager(selection: $page) { Rect(); Rect(); Rect() }", -200., 0., &[1, 2][..], true),
        ];
        for (source, dx, dy, phases, turned) in cases {
            let id = hosted(&format!("{source}.fillWidth().fillHeight()"));
            let surface = [Int(200), Int(200), Double(3.), Int(1), Int(1), Int(4096 | 2), Null, Int(1)];
            requested(id, &[Input::Text("render"), List(&surface), List(&[])]);
            let mut marked = false;
            for &phase in phases {
                let wheel = [Int(3), Double(100.), Double(100.), Double(dx), Double(dy), Int(phase), Int(0), Bool(phase != 0), Int(0), Bool(false)];
                let told = crate::page::program::input_page(id, &[List(&surface), List(&[]), List(&[Double(100.), Double(100.), Int(0), Bool(true)]), List(&[List(&wheel)])]).unwrap();
                marked |= told[4] & 8 != 0;
            }
            assert_eq!(marked, turned, "{source} {dx} {dy}");
            let told = crate::page::program::input_page(id, &[List(&surface), List(&[]), List(&[Double(100.), Double(100.), Int(0), Bool(true)]), List(&[List(&[Int(15), Double(50.), Double(50.)])])]).unwrap();
            assert_eq!(told[4] & 8, 0, "{source} a click");
            assert!(crate::free(id));
        }
    }

    #[test]
    fn a_context_click_and_a_mirrored_wheel_reach_the_document_handlers() {
        use Input::{Bool, Double, Int, List, Null, Text};
        let id = hosted(
            r#"
            state live = ""
            state inputs = ""
            on liveScroll(phase, y, id, t) { if phase == "began" { live += phase + ":" + str(id == null) + ":" + str(t) } }
            on windowInput(kind, dx) { inputs += kind + ":" + str(dx) + "," }
            ScrollView { Rect().frame(width: 200, height: 1000) }.fillWidth().fillHeight()
        "#,
        );
        let surface = [Int(200), Int(200), Double(3.), Int(1), Int(1), Int(4096 | 2), Null, Int(1)];
        requested(id, &[Text("render"), List(&surface), List(&[])]);
        let wheel = [Int(3), Double(100.), Double(100.), Double(7.), Double(-20.), Int(0), Int(0), Bool(false), Int(0), Bool(false)];
        for event in [&[Int(15), Double(50.), Double(50.)][..], &wheel] {
            let packet = [List(&surface), List(&[]), List(&[Double(100.), Double(100.), Int(0), Bool(true)]), List(&[List(event)])];
            let answer = dispatch(id, Some(&[b"LPI1", &written(&packet)[..]].concat()));
            assert_eq!(answer.state, crate::DONE);
            assert!(crate::free(answer.id));
        }
        assert_eq!(slot(id, 1), "menu:0,scroll:-7,");
        assert_eq!(slot(id, 0), "began:true:3");
        assert!(crate::free(id));
    }

    #[test]
    fn a_field_focused_by_a_screen_reader_tells_the_page_once_and_in_order() {
        use Input::{Bool, Int, List, Null, Text};
        install_field_host();
        let heard = |id| crate::with_page_snapshot(id, |s| {
            s.session.effects().iter().filter_map(|effect| match effect {
                loom_runtime::host::Effect::Emit { name, .. } => Some(s.session.values().string(*name).unwrap().to_owned()),
                _ => None,
            }).collect::<Vec<_>>()
        }).unwrap();
        for (kind, start) in [("Search", ""), ("Search", "ab"), ("Text", ""), ("Text", "ab")] {
            let open = || hosted(&format!(r#"state name = "{start}"
                {kind}Field("Name", text: $name).onChange {{ emit("text", newValue) }}.onFocus {{ emit("focus", focused) }}.id("find")"#));
            let spoken = |id, way, text| {
                let identity: i64 = told(id, false).unwrap()[0][0].strip_prefix("Int(").unwrap().strip_suffix(')').unwrap().parse().unwrap();
                let revision = crate::with_page_snapshot(id, |s| s.revision).unwrap();
                let data = written(&[Int(identity), Bool(false), Int(way), Null, Text(text), Int(0), Int(0), Int(200), Int(100), Int(0)]);
                let answer = accessibility_action(id, revision, 0, 14, Some(&[b"LPI1", data.as_slice()].concat()));
                assert_eq!(answer.state, crate::DONE);
                assert!(crate::free(answer.id));
                heard(id)
            };
            let id = open();
            let surface = [Int(200), Int(100), Int(0), Int(1), Int(1), Int(8), Null, Int(1)];
            let keys = [&[Int(16), Text("find"), Int(0)][..], &[Int(12), Text("new")]].map(|event| {
                hosted_input(id, &surface, 0., 0., &[List(event)]).unwrap();
                heard(id)
            });
            assert_eq!(keys, [["focus"], ["text"]], "{kind} {start}");
            assert!(crate::free(id));
            for (way, first, again) in [(4, &keys[..1], vec![]), (5, &keys[..], vec!["text"])] {
                let id = open();
                assert_eq!(spoken(id, way, "new"), first.concat(), "{kind} {start} {way}");
                assert_eq!(spoken(id, way, "newer"), again, "{kind} {start} {way}");
                assert!(crate::free(id));
            }
        }
    }
}
