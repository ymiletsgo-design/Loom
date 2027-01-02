use super::{super::{field, window}, Asks, Input, Note, Page, guest::{self, KeyTurn, Turn}, gestures::{BODY_CANCEL, BODY_DRAG, BODY_UP}, running, waiting::Typed};
use field::{Edit, LoomHostRect, REPEATED_TEXT};
use loom_bridge::{Ground, InstanceId, Point, Pointer, PressTravel, Roll, Stand, Step, commands::{self, control, typing}, keyboard, with_page};
use std::{cell::{Cell, RefCell}, rc::Rc};

const NONE: u32 = u32::MAX;
pub(super) const PASTE: u32 = 4;
const MARKED: u32 = 1;

thread_local! {
    static SESSIONS: Cell<u32> = const { Cell::new(0) };
}
pub(super) const HELD: u32 = 32;
pub(super) const LINE: f64 = 40.;
const SHOWN_MOVE: u32 = 6;
const SHOWN_PRESS: u32 = 7;
pub(super) const SHIFT: u32 = 1;
pub(super) const CONTROL: u32 = 2;
pub(super) const OPTION: u32 = 4;
pub(super) const COMMAND: u32 = 16;
pub(super) const PLATFORM: u32 = 8;
const MODIFIERS: [(u32, u32); 4] = [(SHIFT, 1 << 17), (CONTROL, 1 << 18), (OPTION, 1 << 19), (COMMAND, 1 << 20)];
const NAMES: [(u32, &str); 4] = [(SHIFT, "shift"), (PLATFORM, "cmd"), (OPTION, "option"), (CONTROL, "ctrl")];

const LISTED: [&str; 8] = ["left", "right", "up", "down", "home", "end", "escape", "space"];

pub(super) const PHASE_NONE: i64 = 0;
const PHASE_BEGAN: i64 = 1;
pub(super) const PHASE_CHANGED: i64 = 4;
pub(super) const PHASE_ENDED: i64 = 8;
pub(super) const PHASE_CANCELLED: i64 = 16;

const CONSUMED: u8 = 1;
const REST: f64 = 0.25;
const COPIED: u8 = 2;
const RETURNED: u8 = 16;
const SCROLLED: u8 = 8;
const REFUSED_KEY: u8 = 64;
const HOVER_CHANGED: u8 = 1;
const HOVERED_VIEW_LEFT: u8 = 4;
const KEEPS_CURSOR: u8 = 2;
const DOCUMENT_ASKED: i64 = 1 << 30;

fn offered_text(reply: &[u8]) -> Option<String> {
    let mut reader = Reader(reply.strip_prefix(b"LPU1")?);
    reader.byte()?;
    for _ in 0..reader.count()? {
        reader.take::<5>()?;
    }
    if reader.byte()? != 3 {
        return None;
    }
    reader.text()
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl Reader<'_> {
    pub(super) fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*head)
    }

    pub(super) fn flag(&mut self) -> Option<bool> {
        self.take().map(|[flag]| flag != 0)
    }

    pub(super) fn byte(&mut self) -> Option<u8> {
        self.take().map(|[byte]| byte)
    }

    pub(super) fn number(&mut self) -> Option<f64> {
        self.take().map(f64::from_le_bytes)
    }

    pub(super) fn count(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }

    pub(super) fn whole(&mut self) -> Option<i64> {
        self.take().map(i64::from_le_bytes)
    }

    pub(super) fn pair(&mut self) -> Option<[f64; 2]> {
        Some([f64::from_le_bytes(self.take()?), f64::from_le_bytes(self.take()?)])
    }

    pub(super) fn frame(&mut self) -> Option<[f64; 4]> {
        let mut side = || self.take().map(f64::from_le_bytes);
        Some([side()?, side()?, side()?, side()?])
    }

    pub(super) fn key_argument(&mut self) -> Option<Option<String>> {
        const FALSE: u8 = 1;
        const TEXT: u8 = 5;
        match self.take()? {
            [FALSE] => Some(None),
            [TEXT] => self.text().map(Some),
            _ => None,
        }
    }

    pub(super) fn text(&mut self) -> Option<String> {
        let length = self.count()? as usize;
        let (head, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        String::from_utf8(head.to_vec()).ok()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Typing {
    Text,
    Time,
    Entry,
    Code,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Editor {
    lease: i64,
    pub(super) field: i64,
    typing: Typing,
}

#[derive(Default)]
pub(super) struct Hands {
    pub(super) pointer: Cell<Option<[f64; 2]>>,
    pub(super) keyed: Cell<Option<[f64; 2]>>,
    pub(super) is_pressed: Cell<bool>,
    pub(super) holds_body: Cell<bool>,
    pub(super) is_uncovered: Cell<bool>,
    pub(super) lent: Cell<Option<[u64; 2]>>,
    pub(super) app_focus: Cell<u64>,
    took_press: Cell<bool>,
    lifted: Cell<bool>,
    keeps_keys: Cell<bool>,
    pub(super) turns: Cell<bool>,
    notched: Cell<bool>,
    sweeps: Cell<bool>,
    begins: Cell<bool>,
    is_swept: Cell<bool>,
    is_unphased: Cell<bool>,
    kept: Cell<Option<f64>>,
    is_finger: Cell<bool>,
    resting: Cell<Option<([f64; 2], u64)>>,
    rests: Cell<u64>,
    looked: Cell<Option<[u64; 2]>>,
    editor: Cell<Option<Editor>>,
    left: Cell<Option<i64>>,
    pub(super) selected: Cell<[u32; 2]>,
    pub(super) caret: Cell<[f64; 4]>,
    pub(super) dropped: RefCell<super::drops::Dropped>,
    pub(super) copied: RefCell<Option<(u64, Vec<u64>, String)>>,
    pub(super) correcting: RefCell<Option<super::corrections::Correcting>>,
    before_press: RefCell<Option<String>>,
    pressed_with: Cell<[u32; 2]>,
    session: Cell<u32>,
    pub(super) types: Cell<bool>,
    led: Cell<Option<InstanceId>>,
    pub(super) pinched: Cell<[Option<u64>; 2]>,
    pub(super) stand: Cell<Option<Stand>>,
    cursor: Cell<Option<u32>>,
    chosen: Cell<Option<u32>>,
    shown: RefCell<String>,
    drawn: RefCell<(String, [u32; 4])>,
}

impl Hands {
    pub(super) fn new(types: bool) -> Self {
        Self { types: Cell::new(types), ..Self::default() }
    }

    pub(super) fn cursor(&self) -> Option<u32> {
        self.chosen.get().or(self.cursor.get())
    }

    pub(super) fn editor(&self) -> Option<Editor> {
        self.editor.get()
    }

    fn look_anew(&self) {
        self.looked.set(Some([u64::MAX; 2]));
    }
}

pub(super) fn flags(modifiers: u32) -> i64 {
    let named = MODIFIERS.iter().filter(|(mask, _)| modifiers & mask != 0);
    named.fold(i64::from(modifiers & 0x1f), |flags, (_, flag)| flags | i64::from(*flag))
}

fn is_shortcut(name: &str, modifiers: u32) -> bool {
    let held = modifiers & (CONTROL | OPTION | PLATFORM | COMMAND);
    (held == CONTROL | COMMAND || held == PLATFORM | COMMAND) && matches!(name.as_bytes(), [letter] if letter.is_ascii_alphanumeric())
}

pub(super) fn documented(name: &str) -> &str {
    match name {
        "enter" => "return",
        "backspace" => "delete",
        "delete" => "forwardDelete",
        "pageup" => "pageUp",
        "pagedown" => "pageDown",
        name => name,
    }
}

fn drag(kind: i64, at: [f64; 2], modifiers: u32) -> [Input<'static>; 5] {
    let [x, y] = point(at);
    [Input::Int(kind), x, y, Input::Double(PressTravel::DRAG_THRESHOLD), Input::Int(flags(modifiers))]
}

fn held_names(modifiers: u32) -> Vec<Input<'static>> {
    NAMES.iter().filter(|(mask, _)| modifiers & mask != 0).map(|&(_, name)| Input::Text(name)).collect()
}

pub(super) fn point([x, y]: [f64; 2]) -> [Input<'static>; 2] {
    [Input::Double(x), Input::Double(y)]
}

impl Page {
    pub(super) fn give(&self, at: [f64; 2], modifiers: i64, editor: Option<Editor>, rows: &[Input<'_>]) -> Option<Vec<u8>> {
        let [x, y] = point(at);
        let told = [Input::Int(control::OVERHEARD), Input::Bool(false)];
        let is_told = rows.iter().any(|row| matches!(row, Input::List([Input::Int(control::PRESS | control::CONTEXT_MENU | control::WHEEL), ..])));
        let rows = if is_told && (self.0.is_inner || !self.0.inner.borrow().is_empty()) { [rows, &[Input::List(&told)]].concat() } else { rows.to_vec() };
        let rows = &rows[..];
        let editor = editor.map(|editor| [self.0.id as i64, editor.field, editor.lease].map(Input::Int));
        let place = [x, y, Input::Int(modifiers), Input::Bool(true), editor.as_ref().map_or(Input::Null, |editor| Input::List(editor))];
        let place = &place[..if editor.is_some() { 5 } else { 4 }];
        let reply = self.0.view.get().with(|settings| {
            loom_bridge::input_page(self.0.id, &[settings, Input::List(&[]), Input::List(place), Input::List(rows)])
        });
        self.collect();
        self.open_link();
        self.changed();
        let reply = reply.filter(|reply| reply.len() > 4);
        if reply.as_ref().is_some_and(|reply| reply[4] & REFUSED_KEY != 0) {
            super::beep();
        }
        if editor.is_none() && let Some(text) = reply.as_deref().and_then(offered_text) && let Some(text) = field::sanitized_c_box(&text) {
            super::super::drag_out::loom_host_drag_text(text.as_ref());
        }
        reply
    }

    pub(super) fn open_link(&self) {
        if self.0.is_guest {
            return;
        }
        let link = with_page(self.0.id, |page| page.take_unhandled_link()).flatten();
        if !self.0.view.get().is_capturing && let Some(link) = link.as_deref().and_then(field::sanitized_c_box) {
            window::loom_host_open_url(link.as_ref());
        }
    }

    pub(super) fn touch(&self, at: [f64; 2], modifiers: u32, row: &[Input<'_>]) -> bool {
        self.give(at, flags(modifiers), None, &[Input::List(row)]).is_some_and(|reply| reply[4] & CONSUMED != 0)
    }

    fn edit(&self, modifiers: i64, event: &[Input<'_>]) -> bool {
        let Some(editor) = self.0.hands.editor.get() else { return false };
        let Some(reply) = self.give([0.; 2], modifiers, Some(editor), &[Input::List(event)]) else { return false };
        if reply[4] & COPIED != 0 && let Some(text) = Reader(&reply[5..]).text() {
            self.copy(&text);
        }
        if reply[4] & RETURNED != 0 {
            self.take_return();
        }
        self.publish();
        reply[4] & CONSUMED != 0
    }

    pub(super) fn copy(&self, text: &str) {
        if let Some(copied) = field::sanitized_c_box(text) {
            window::loom_host_copy(copied.as_ref());
            self.note(Note::Copied(text));
        }
    }

    fn closed_search(&self, [x, y]: [f64; 2]) -> Option<u64> {
        let scale = self.0.view.get().scale;
        with_page(self.0.id, |page| {
            let (field, clears) = page.search_press(Point { x, y }, scale).ok()??;
            (!clears && page.focused_identity() != Some(field)).then_some(field.0)
        })?
    }

    pub(super) fn focus(&self, place: Input<'_>, at: [f64; 2], clicks: u32, extends: bool) {
        let [x, y] = point(at);
        let row = [Input::Int(typing::FOCUS), place, x, y, Input::Int(clicks.into()), Input::Bool(extends)];
        self.type_row(&row);
    }

    pub(super) fn type_row(&self, row: &[Input<'_>]) {
        self.give([0.; 2], 0, None, &[Input::List(row)]);
        self.publish();
    }

    pub(super) fn editor(&self, question: &[Input<'_>]) -> Option<Vec<u8>> {
        let editor = self.0.hands.editor.get()?;
        let handle = [self.0.id as i64, editor.field, editor.lease].map(Input::Int);
        self.ask(&[&[Input::Text("editing"), Input::List(&handle)], question].concat())
    }

    pub(super) fn publish(&self) {
        self.show_field(false);
    }

    fn show_field(&self, is_drawn: bool) {
        if !self.0.hands.types.get() {
            return;
        }
        let answer = self.ask(&[Input::Text("editing")]).unwrap_or_default();
        let next = self.shown_field(&mut Reader(&answer), is_drawn);
        if next.is_none() {
            self.retract();
        }
    }

    fn retract(&self) -> bool {
        let left = self.0.hands.editor.take();
        if let Some(editor) = left {
            self.0.hands.left.set(Some(editor.field));
            field::leave_to_host();
            if let Some(window) = running() {
                window.tell_typing(self.0.id, None);
            }
        }
        left.is_some()
    }

    pub(super) fn silence(&self) {
        self.0.hands.types.set(false);
        self.retract();
    }

    pub(super) fn hand_keys(&self) -> (Option<Self>, bool) {
        self.follow_focus_calls(true);
        if self.is_alone() {
            return (Some(self.clone()), false);
        }
        let mine = self.focused();
        if self.0.hands.led.replace(mine) != mine && mine.is_some() {
            self.tree().iter().filter(|page| !Rc::ptr_eq(&page.0, &self.0)).for_each(Self::rest_own);
        }
        let typist = self.typist();
        self.place_inner();
        let mut is_moved = false;
        for page in self.tree() {
            if typist.as_ref().is_none_or(|typist| !Rc::ptr_eq(&typist.0, &page.0)) {
                page.0.hands.types.set(false);
                is_moved |= page.retract();
            }
        }
        if let Some(typist) = &typist {
            typist.0.hands.types.set(true);
        }
        (typist, is_moved)
    }

    pub(super) fn rest(&self) {
        for page in self.tree() {
            page.rest_own();
        }
    }

    pub(super) fn rest_own(&self) {
        if self.with(|page| page.focused_identity()).flatten().is_some() {
            self.edit(0, &[Input::Int(typing::UNMARK)]);
            self.end_typing();
        }
    }

    fn shown_field(&self, answer: &mut Reader<'_>, is_drawn: bool) -> Option<()> {
        let hands = &self.0.hands;
        let (lease, _, field) = (answer.whole()?, answer.count()?, answer.whole()?);
        let typing = with_page(self.0.id, |page| {
            if page.code_caret(None).is_some() {
                Typing::Code
            } else if page.entry_frame().is_some() {
                Typing::Entry
            } else if page.types_time() {
                Typing::Time
            } else {
                Typing::Text
            }
        })?;
        let editor = Editor { lease, field, typing };
        if hands.editor.replace(Some(editor)) != Some(editor) {
            let session = (SESSIONS.get() + 1) % field::OWN;
            SESSIONS.set(session);
            hands.session.set(session | field::OWN);
            if let Some(window) = running() {
                for page in window.tree().iter().filter(|page| page.0.id != self.0.id || page.0.hands.left.get() != Some(field)) {
                    page.0.hands.left.set(None);
                }
                window.release_held();
                window.tell_typing(self.0.id, Some([field, lease]));
            }
        }
        let show = |text: &str, is_secret, [anchor, caret, from, to]: [u32; 4], frame: [f64; 4]| {
            let frame = hands.stand.get().map_or(frame, |stand| stand.out(frame));
            let [x, y, width, height] = frame.map(|side| side as f32);
            let text = field::sanitized_c_box(text)?;
            field::show_own(hands.session.get(), text.as_ref(), is_secret, [anchor, caret, from, to], [x, y, width, height]);
            Some(())
        };
        if typing != Typing::Text {
            let frame = if typing == Typing::Time { [0.; 4] } else { answer.frame()? };
            let caret = if typing == Typing::Code { answer.count()? } else { 0 };
            return show("", true, [caret, caret, NONE, NONE], frame);
        }
        let mut shown = hands.shown.borrow_mut();
        *shown = answer.text()?;
        let is_secret = answer.count()? != 0;
        let places = [answer.count()?, answer.count()?, answer.count()?, answer.count()?];
        let (undo, caret) = (answer.count()?, answer.frame()?);
        let [anchor, head, from, to] = places;
        hands.selected.set([anchor.min(head), anchor.max(head)]);
        hands.caret.set(caret);
        let is_measured = hands.drawn.borrow().1 == places && hands.drawn.borrow().0 == *shown;
        if is_drawn && !is_measured {
            hands.drawn.replace((shown.clone(), places));
            self.0.is_changed.set(true);
        } else if is_drawn {
            self.note(Note::Field {
                session: hands.session.get(),
                text: (!is_secret).then_some(&*shown),
                selection: [anchor, head],
                marked: (from != NONE).then_some([from, to]),
                undo,
                caret,
            });
        }
        show(&shown, is_secret, places, caret)
    }

    pub(super) fn follow(&self) {
        let hands = &self.0.hands;
        let is_turning = hands.turns.get();
        self.roll_frame();
        self.check_hold();
        let lifted = self.with(|page| page.lifted_row_hole()).flatten().is_some();
        if !hands.lifted.replace(lifted) && lifted {
            self.rest();
        }
        let stamp = self.read(|page| [page.session.revision(), page.session.evaluations()]);
        let is_stirred = hands.looked.replace(stamp).is_some_and(|looked| Some(looked) != stamp) || is_turning || self.deadline() <= self.0.view.get().now;
        if let Some(at) = hands.pointer.get().filter(|_| !self.0.holder.borrow().presses_inner()) {
            let [x, y] = point(at);
            let look = self.ask(&[Input::Text("pointer"), x, y, Input::Bool(false)]).unwrap_or_default();
            let is_due = if hands.is_pressed.get() { HOVERED_VIEW_LEFT } else { HOVER_CHANGED };
            if is_stirred && look.first().is_some_and(|look| look & is_due != 0) {
                self.touch(at, 0, &[Input::Int(control::HOVER), x, y, Input::Null, Input::Bool(true)]);
            }
            if hands.is_pressed.get() {
                return self.show_field(true);
            }
            let cursor = look.get(1..).and_then(|look| Reader(look).count()).filter(|&cursor| cursor != NONE);
            let keeps_own = look.first().is_some_and(|look| look & KEEPS_CURSOR != 0);
            let chosen = self.0.host.cursor.get().filter(|_| !keeps_own && self.0.host.place.get() == at);
            hands.cursor.set(cursor);
            hands.chosen.set(chosen);
        }
        self.show_field(true);
    }

    pub(super) fn hold(&self) -> f64 {
        with_page(self.0.id, |page| page.hold_deadline()).flatten().unwrap_or(f64::INFINITY)
    }

    fn lift_row(&self) {
        for page in self.tree() {
            if let Some(at) = page.0.hands.pointer.get().filter(|_| page.0.hands.is_pressed.get()) {
                let [x, y] = point(at);
                page.touch(at, 0, &[Input::Int(control::CHECK_HOLD), x, y, Input::Bool(true), Input::Bool(true)]);
            }
        }
    }

    fn check_hold(&self) {
        let hands = &self.0.hands;
        if self.hold() <= self.0.view.get().now
            && let Some(at) = hands.pointer.get().filter(|_| hands.is_pressed.get())
        {
            let [x, y] = point(at);
            self.touch(at, 0, &[Input::Int(control::CHECK_HOLD), x, y]);
        }
    }

    pub(super) fn roll_frame(&self) {
        if self.0.hands.turns.get() {
            self.turn([0.; 2], 0, &[Input::List(&[Input::Int(control::WHEEL_FRAME)])]);
        }
    }

    fn turn(&self, at: [f64; 2], modifiers: u32, rows: &[Input<'_>]) -> bool {
        let rests = [Input::List(&[Input::Int(control::HOST_BOUNCES), Input::Bool(true)]), Input::List(&[Input::Int(control::HOST_RESTS), Input::Bool(window::ends_scroll_at_rest())])];
        let reply = self.give(at, flags(modifiers), None, &[&rests[..], rows].concat());
        if self.0.is_guest && reply.as_ref().is_some_and(|reply| reply[4] & SCROLLED != 0) {
            loom_bridge::ask_children(self.0.id, vec![guest::SCROLLED]);
        }
        let is_consumed = reply.is_some_and(|reply| reply[4] & CONSUMED != 0);
        self.0.hands.turns.set(is_consumed);
        is_consumed
    }

    fn wheel(&self, at: [f64; 2], by: [f64; 2], is_precise: bool, [phase, momentum]: [i64; 2], modifiers: u32) -> bool {
        let rolls = [Input::Int(control::WHEEL_RULES), Input::Bool(!self.0.view.get().is_capturing), Input::Bool(false)];
        let [x, y] = point(at);
        let [dx, dy] = point(by.map(|side| if is_precise { side } else { side / LINE }));
        let phases = [phase, momentum].map(Input::Int);
        let wheel = [
            Input::Int(control::WHEEL), x, y, dx, dy, phases[0], phases[1], Input::Bool(is_precise), Input::Int(flags(modifiers)), Input::Bool(true),
        ];
        self.0.hands.keyed.set(None);
        if is_precise {
            self.0.hands.sweeps.set(momentum == PHASE_NONE && phase != PHASE_ENDED && phase != PHASE_CANCELLED);
        }
        let is_consumed = self.turn(at, modifiers, &[Input::List(&rolls), Input::List(&wheel)]);
        self.0.hands.turns.set(true);
        is_consumed
    }

    pub(super) fn roll(&self, roll: Roll, at: [f64; 2], by: [f64; 2], phases: [i64; 2], speed: Option<[f64; 2]>, modifiers: u32) -> bool {
        let give = |page: &Self, at: [f64; 2]| {
            if let Some(speed) = speed {
                let [x, y] = point(speed);
                page.touch(at, 0, &[Input::Int(control::LIFT_SPEED), x, y]);
            }
            if matches!(roll, Roll::Notch | Roll::Finger) {
                page.0.hands.pointer.set(Some(at));
            }
            page.wheel(at, by, roll != Roll::Notch, phases, modifiers)
        };
        if self.0.inner.borrow().is_empty() {
            return give(self, at);
        }
        self.overhear_wheel(roll, at, by, phases, modifiers);
        if matches!(roll, Roll::Notch | Roll::Finger) {
            self.with(|page| page.dismiss_tooltips());
        }
        let now = self.0.view.get().now;
        let [x, y] = at;
        self.forget_heard();
        if matches!(roll, Roll::Notch | Roll::Finger) {
            self.ask_views(Point { x, y }, Asks::Wheel);
        }
        let notched = self.0.holder.borrow().notched(now);
        let offers = self.0.holder.borrow_mut().roll(roll, Point { x, y }, by, now, |slot| self.held_in(slot));
        let [mut is_consumed, mut gave_own] = [false; 2];
        for offer in offers {
            let Some(page) = self.held(offer.page) else { continue };
            page.move_clock(now);
            gave_own |= offer.page == self.0.id;
            let places = loom_bridge::scroll_places(page.0.id, offer.at);
            let is_swept_over = roll == Roll::Notch && offer.page != self.0.id && self.0.hands.is_swept.get() && page.0.hands.sweeps.get();
            let keeps = (roll == Roll::Finger || roll == Roll::Notch && notched == Some(offer.page)) && offer.page != self.0.id
                && loom_bridge::keeps_wheel(page.0.id, offer.at, by[0].abs() > by[1].abs());
            if give(&page, [offer.at.x, offer.at.y]) | (loom_bridge::scroll_places(page.0.id, offer.at) != places) || is_swept_over || keeps {
                self.0.holder.borrow_mut().took(offer.page);
                is_consumed = true;
                if roll != Roll::Lift {
                    break;
                }
            }
        }
        if matches!(roll, Roll::Notch | Roll::Finger) || self.0.hands.pointer.get().is_some() || self.0.holder.borrow().under().is_some() {
            let rests = self.0.holder.borrow().at();
            self.ask_views(rests, Asks::Pointer);
            let steps = self.0.holder.borrow_mut().rolled(gave_own, |slot, at| self.held_at(slot, at));
            self.give_steps(steps, 0, modifiers);
        }
        is_consumed
    }

    fn turn_captured(&self, at: [f64; 2], by: [f64; 2], is_precise: bool) {
        if by != [0.; 2] && self.has_wheel_handler(at) {
            self.wheel(at, by, is_precise, [PHASE_NONE; 2], 0);
        }
    }

    pub(super) fn end_sweep(&self) {
        if self.0.hands.sweeps.get() {
            self.wheel([0.; 2], [0.; 2], true, [PHASE_CANCELLED, PHASE_NONE], 0);
        }
    }

    pub(super) fn cancel_rolling(&self) {
        self.0.holder.borrow_mut().stop_rolling();
        let inner = self.0.inner.borrow().iter().map(|held| held.page.clone()).collect::<Vec<_>>();
        for page in inner.iter().chain([self]) {
            page.touch([0.; 2], 0, &[Input::Int(control::CANCEL_SCROLL)]);
        }
    }

    fn is_over_pager(&self, [x, y]: [f64; 2]) -> bool {
        let ground = self.0.holder.borrow().ground(Point { x, y }, self.0.has_views.get(), |slot, at| self.held_at(slot, at));
        self.ask(&[Input::Text("hitPager"), Input::Double(x), Input::Double(y)]).is_some()
            || matches!(ground, Ground::Inner(page, at) if self.held(page).is_some_and(|page| page.is_over_pager([at.x, at.y])))
    }

    fn holds_axis(&self, at: [f64; 2]) -> bool {
        self.ask(&[Input::Text("wheelAxis")]).is_some() || self.inner_under(at).is_some_and(|(page, local)| page.holds_axis(local))
    }

    pub(super) fn scroll(&self, at: [f64; 2], by: [f64; 2], is_precise: bool, modifiers: u32) {
        if is_precise && self.0.hands.notched.take() {
            self.stop_wheel();
            if !self.0.hands.is_swept.get() {
                self.0.holder.borrow_mut().stop_rolling();
            }
        }
        let now = self.0.view.get().now;
        let is_kept = self.0.hands.kept.get().is_some_and(|since| now - since <= REST);
        if is_precise && !self.0.hands.is_swept.get() && !is_kept && by[0].abs() > by[1].abs() && self.is_over_pager(at) {
            self.begin_sweep(true, false);
            self.0.hands.is_unphased.set(true);
        }
        self.await_rest(at, is_precise);
        if self.has_popup() {
            self.over_popup(at, |page, at| page.scroll(at, by, is_precise, modifiers));
        } else if !self.shows_menu() && !self.host_takes_wheel(Turn::First, at, by, is_precise, modifiers) {
            let hands = &self.0.hands;
            let phase = match () {
                () if !is_precise => PHASE_NONE,
                () if hands.begins.take() => PHASE_BEGAN,
                () if hands.is_swept.get() => PHASE_CHANGED,
                () => PHASE_NONE,
            };
            let [x, y] = at;
            let places = || loom_bridge::scroll_places(self.0.id, Point { x, y });
            let before = (is_precise || self.is_led()).then(places);
            hands.notched.set(!is_precise);
            let is_taken = self.roll(if is_precise { Roll::Finger } else { Roll::Notch }, at, by, [phase, PHASE_NONE], None, modifiers);
            if !is_taken && !is_precise && before.as_ref().is_some_and(|before| places() == *before) {
                self.host_takes_wheel(Turn::Left, at, by, is_precise, modifiers);
            }
            let is_upright = || by[1].abs() > by[0].abs() && (is_taken || before.is_some_and(|before| places() != before) || self.holds_axis(at));
            if is_precise && !hands.is_swept.get() && (is_kept || is_upright()) {
                hands.kept.set(Some(now));
            }
        }
    }

    pub(super) fn glide(&self, at: [f64; 2], by: [f64; 2]) -> bool {
        if self.has_popup() {
            return self.over_popup(at, |page, at| page.glide(at, by)).unwrap_or(false);
        }
        let momentum = if by == [0.; 2] { PHASE_ENDED } else { PHASE_CHANGED };
        let is_rolled = !self.0.host.took.get() && self.roll(Roll::Momentum, at, by, [PHASE_NONE, momentum], None, 0);
        is_rolled || self.host_takes_glide(at, by)
    }

    fn await_rest(&self, at: [f64; 2], is_precise: bool) {
        let hands = &self.0.hands;
        hands.resting.set(None);
        if self.0.is_inner || !is_precise || hands.is_finger.get() || !(hands.is_unphased.get() || window::ends_scroll_at_rest()) {
            return;
        }
        let rest = hands.rests.get() + 1;
        hands.rests.set(rest);
        hands.resting.set(Some((at, rest)));
        self.after(REST, move |page| {
            if page.0.hands.resting.get().is_some_and(|(_, awaited)| awaited == rest) {
                page.end_scroll([0.; 2]);
            }
        });
    }

    fn end_scroll(&self, velocity: [f64; 2]) -> bool {
        self.0.hands.resting.set(None);
        !self.is_looking() && (self.host_takes_wheel(Turn::Ended, [0.; 2], velocity, true, 0) || self.lift(velocity))
    }

    pub(super) fn begin_sweep(&self, is_started: bool, is_finger: bool) {
        self.0.hands.resting.set(None);
        self.0.hands.is_finger.set(is_finger);
        self.0.hands.begins.set(is_started);
        self.0.hands.is_swept.set(is_started);
        self.0.hands.is_unphased.set(false);
        self.0.holder.borrow_mut().touch_rolling(is_started && is_finger);
    }

    fn lift(&self, velocity: [f64; 2]) -> bool {
        self.begin_sweep(false, false);
        if let Some(page) = self.menu_under() {
            return page.lift(velocity);
        }
        let rolled = self.0.holder.borrow().rolled_at().map(|at| [at.x, at.y]);
        let Some(at) = self.0.hands.pointer.get().or(rolled) else { return false };
        self.roll(Roll::Lift, at, [0.; 2], [PHASE_ENDED, PHASE_NONE], Some(velocity), 0);
        false
    }

    pub(super) fn hover_again(&self) {
        let Some(at) = self.0.hands.pointer.get() else { return };
        if self.is_alone() {
            self.own_pointer(0, at, 0, 0, 0);
        } else {
            self.held_pointer(Pointer::Move { held: false }, at, 0, 0);
        }
    }

    pub(super) fn is_background(&self, [x, y]: [f64; 2]) -> bool {
        if self.has_popup() || self.shows_menu() {
            return false;
        }
        self.ask_views(Point { x, y }, Asks::Pointer);
        let ground = self.0.holder.borrow().ground(Point { x, y }, self.0.has_views.get(), |slot, at| self.held_at(slot, at));
        match ground {
            Ground::Free => true,
            Ground::Taken => false,
            Ground::Inner(page, at) => self.held(page).is_some_and(|page| page.is_background([at.x, at.y])),
        }
    }

    pub(super) fn pointer(&self, kind: u32, at: [f64; 2], button: u32, clicks: u32, modifiers: u32) {
        if !self.0.is_inner {
            self.hand_on_press();
            loom_bridge::take_passed_press();
            if matches!((kind, button, clicks), (1, 0, _) | (4, _, 1)) {
                self.end_lost_drags(modifiers);
            }
        }
        self.forget_heard();
        let hands = &self.0.hands;
        if kind == 0 && hands.resting.get().is_some_and(|(rested, _)| rested != at) {
            self.end_scroll([0.; 2]);
        }
        if matches!(kind, 1 | 2) || kind == 0 && hands.pointer.get() != Some(at) {
            hands.keyed.set(None);
        }
        if self.has_popup() {
            return self.point_at_popup(kind, at, button, clicks, modifiers);
        }
        if self.shows_menu() {
            if kind == 3 {
                return self.leave(None);
            }
            hands.pointer.set(Some(at));
            return self.point_at_menu(kind, at);
        }
        self.overhear_pointer(kind, at, button, clicks, modifiers);
        if matches!((kind, button), (0, 0) | (1, _)) {
            let [x, y] = at;
            loom_bridge::ask_shapes(self.0.id, Point { x, y }, |slot| self.held_in(slot).is_some());
        }
        if self.is_alone() {
            return self.own_pointer(kind, at, button, clicks, modifiers);
        }
        if cfg!(target_os = "linux") && (kind, button) == (1, 2) {
            return self.paste_selection_within(at);
        }
        let holds_right = self.0.holder.borrow().holds_right();
        let pointer = match (kind, button) {
            (0, 0) => Pointer::Move { held: false },
            (0, 1) => Pointer::Move { held: true },
            (0, _) if holds_right => Pointer::RightDrag,
            (1, 0) => Pointer::Press,
            (1, 1) => Pointer::RightPress,
            (2, 0) => Pointer::Release,
            (2, 1) if holds_right => Pointer::RightRelease,
            (3, _) => Pointer::Leave,
            (4, 0) => Pointer::Cancel,
            (4, _) => Pointer::Lost,
            _ => return self.own_pointer(kind, at, button, clicks, modifiers),
        };
        self.held_pointer(pointer, at, clicks, modifiers);
    }

    fn end_lost_drags(&self, modifiers: u32) {
        for page in self.tree() {
            if let Some(Point { x, y }) = page.with(|page| page.left_drag_point()).flatten() {
                page.touch([x, y], modifiers, &drag(control::DRAG_END, [x, y], modifiers));
            }
        }
    }

    fn held_pointer(&self, pointer: Pointer, at: [f64; 2], clicks: u32, modifiers: u32) -> bool {
        let [x, y] = at;
        if pointer == Pointer::Press {
            self.0.hands.pressed_with.set([clicks, modifiers]);
            let reaches = self.reaches_field(at);
            self.0.holder.borrow_mut().reach_field(reaches);
        }
        if !matches!(pointer, Pointer::Move { held: true } | Pointer::RightDrag) {
            self.ask_views(Point { x, y }, Asks::Pointer);
        }
        let steps = self.0.holder.borrow_mut().pointer(pointer, Point { x, y }, |slot, at| self.held_at(slot, at));
        self.follow_steps(pointer, steps, at, clicks, modifiers)
    }

    fn reaches_field(&self, at: [f64; 2]) -> bool {
        self.inner_under(at).is_some_and(|(page, spot)| {
            let [x, y] = point(spot);
            page.ask(&[Input::Text("fieldTakesPress"), x, y]).is_some_and(|field| !field.is_empty()) || page.reaches_field(spot)
        })
    }

    pub(super) fn hand_on_press(&self) {
        let is_mine = |from: &u64| self.tree().iter().any(|page| page.0.id == *from);
        let Some(from) = loom_bridge::passed_press().filter(is_mine) else { return };
        loom_bridge::take_passed_press();
        if self.has_popup() || self.shows_menu() {
            return;
        }
        for page in self.tree() {
            let steps = page.0.holder.borrow_mut().hand_on(from);
            if let Some(at) = steps.last().and_then(|step| step.at) {
                let [clicks, modifiers] = page.0.hands.pressed_with.get();
                page.follow_steps(Pointer::Press, steps, [at.x, at.y], clicks, modifiers);
                return;
            }
        }
    }

    fn follow_steps(&self, pointer: Pointer, steps: Vec<Step>, at: [f64; 2], clicks: u32, modifiers: u32) -> bool {
        let hands = &self.0.hands;
        let keys_to = self.0.holder.borrow().keys_to();
        if let Some(took) = keys_to {
            if !self.0.is_inner {
                self.forget_focus_calls();
            }
            let others = self.0.inner.borrow().iter().filter(|held| held.page.0.id != took).map(|held| held.page.clone()).collect::<Vec<_>>();
            others.iter().for_each(Self::rest);
            if took != self.0.id {
                self.rest_own();
            }
            if !self.0.is_inner {
                self.hand_keys();
            }
        }
        let is_used = self.give_steps(steps, clicks, modifiers);
        if pointer == Pointer::Release {
            hands.look_anew();
        }
        if matches!(pointer, Pointer::Press | Pointer::RightPress) {
            self.with(|page| page.dismiss_tooltips());
        }
        if keys_to.is_some() && !self.0.is_inner && let Some(typist) = self.hand_keys().0 {
            typist.publish();
        }
        if pointer != Pointer::RightPress || is_used || self.0.holder.borrow().under().is_none() {
            return is_used;
        }
        self.0.holder.borrow_mut().pass_right();
        self.press_own_menu(at, modifiers)
    }

    fn press_own_menu(&self, at: [f64; 2], modifiers: u32) -> bool {
        let is_used = self.press_menu(at, modifiers);
        if is_used {
            self.tree().into_iter().filter(|page| page.0.id != self.0.id).for_each(|page| page.end_typing());
        }
        is_used
    }

    fn right_press(&self, at: [f64; 2], clicks: u32, modifiers: u32) -> bool {
        self.0.hands.keyed.set(None);
        if self.has_popup() || self.shows_menu() {
            self.pointer(1, at, 1, clicks, modifiers);
            return true;
        }
        if self.is_alone() { self.press_menu(at, modifiers) } else { self.held_pointer(Pointer::RightPress, at, clicks, modifiers) }
    }

    pub(super) fn give_steps(&self, steps: Vec<Step>, clicks: u32, modifiers: u32) -> bool {
        let mut is_used = false;
        for step in steps {
            let Some(page) = self.held(step.page) else { continue };
            page.move_clock(self.0.view.get().now);
            let at = step.at.map(|at| [at.x, at.y]);
            let is_own = page.0.id == self.0.id;
            let (kind, button) = match step.pointer {
                Pointer::Move { held } => (0, held.into()),
                Pointer::Press => (1, 0),
                Pointer::Release => (2, 0),
                Pointer::RightPress => {
                    let Some(at) = at else { continue };
                    if is_own {
                        is_used |= page.press_own_menu(at, modifiers);
                    } else if page.right_press(at, clicks, modifiers) {
                        self.end_typing();
                        is_used = true;
                    }
                    continue;
                }
                Pointer::RightDrag => (0, 2),
                Pointer::RightRelease => (2, 1),
                Pointer::Cancel => (4, 0),
                Pointer::Lost => (4, 1),
                Pointer::Leave if is_own => {
                    page.leave(at);
                    continue;
                }
                Pointer::Leave => {
                    let is_held = self.0.holder.borrow().sweeping() == Some(page.0.id);
                    if page.0.hands.sweeps.get() && !is_held && let Some(at) = at {
                        page.wheel(at, [0.; 2], true, [PHASE_CANCELLED, PHASE_NONE], modifiers);
                    }
                    page.leave_all(at);
                    continue;
                }
            };
            let Some(at) = at else { continue };
            if !is_own && step.pointer == Pointer::Press {
                page.0.hands.keeps_keys.set(self.0.hands.keeps_keys.get() || self.0.holder.borrow().keys_to().is_none());
            }
            if !is_own && kind == 1 && page.0.hands.pointer.get().is_none() {
                page.pointer(0, at, 0, 0, modifiers);
            }
            if is_own {
                page.own_pointer(kind, at, button, clicks, modifiers);
            } else {
                page.pointer(kind, at, button, clicks, modifiers);
            }
        }
        self.quiet_tooltip();
        is_used
    }

    pub(super) fn quiet_tooltip(&self) {
        if self.pointed().skip(1).any(|page| page.with(|page| page.is_tooltip_aimed()) == Some(true)) {
            self.with(|page| page.leave_tooltip());
        }
    }

    pub(super) fn leave_all(&self, at: Option<[f64; 2]>) {
        if !self.0.inner.borrow().is_empty() {
            let mut steps = self.0.holder.borrow_mut().pointer(Pointer::Leave, Point::default(), |slot, at| self.held_at(slot, at));
            steps.retain(|step| step.page != self.0.id);
            self.give_steps(steps, 0, 0);
        }
        self.leave(at);
    }

    fn leave(&self, at: Option<[f64; 2]>) {
        loom_bridge::forget_shapes(self.0.id);
        self.0.hands.pointer.set(None);
        self.0.hands.chosen.set(None);
        let from = at.map(point);
        let exit = [Input::Int(control::HOVER), Input::Null];
        let exit = from.map_or_else(|| exit.to_vec(), |from| [&exit[..], &from].concat());
        self.give([0.; 2], 0, None, &[Input::List(&[Input::Int(control::HOVER)]), Input::List(&exit)]);
    }

    fn own_pointer(&self, kind: u32, at: [f64; 2], button: u32, clicks: u32, modifiers: u32) {
        let hands = &self.0.hands;
        let [x, y] = point(at);
        let is_shifted = modifiers & SHIFT != 0;
        match (kind, button) {
            (0, _) if hands.holds_body.get() && self.move_body(if button == 1 { BODY_DRAG } else { BODY_UP }, at) => hands.pointer.set(Some(at)),
            (0, 1) if hands.is_pressed.get() => {
                hands.pointer.set(Some(at));
                let moved = [Input::Int(control::MOVE_PRESS), x, y, Input::Double(PressTravel::DRAG_THRESHOLD)];
                self.give(at, flags(modifiers), None, &[Input::List(&moved), Input::List(&drag(control::DRAG_MOVE, at, modifiers))]);
                if hands.editor.get().is_some_and(|editor| editor.typing == Typing::Entry) {
                    self.edit(0, &[Input::Int(typing::DRAG), x, y, Input::Bool(is_shifted)]);
                }
            }
            (0, 2..) | (2, 1) if self.is_right_dragged() => {
                hands.pointer.set(Some(at));
                self.drag_right(if kind == 0 { control::DRAG_MOVE } else { control::DRAG_END }, at, modifiers);
            }
            (0, _) => {
                if button == 0 && self.is_right_dragged() {
                    self.drag_right(control::DRAG_END, at, modifiers);
                }
                hands.pointer.set(Some(at));
                self.touch(at, modifiers, &[Input::Int(control::HOVER), x, y, Input::Null, Input::Bool(false)]);
            }
            (1, 0) if self.starts_look(at, modifiers) => self.rest_own(),
            (1, 0) => {
                hands.pointer.set(Some(at));
                hands.is_pressed.set(true);
                hands.before_press.replace(self.selected_now());
                let keeps_keys = hands.keeps_keys.get();
                let kept = [Input::Bool(true), Input::List(&[]), Input::Bool(false)];
                let press = [Input::Int(control::PRESS), x, y, Input::Int(clicks.into()), Input::List(&kept)];
                let press = &press[..if keeps_keys { 5 } else { 4 }];
                let keeps = [Input::Int(control::KEEPS_FOCUS)];
                let rows = [Input::List(&keeps), Input::List(press), Input::List(&[Input::Int(control::DRAG_BEGIN), x, y])];
                let keeps_focus = super::guest::FIELD_KEEPS_FOCUS.get();
                self.give(at, flags(modifiers), None, &rows[usize::from(!keeps_focus || keeps_keys)..]);
                match self.closed_search(at) {
                    _ if self.grabs_body(at) => hands.holds_body.set(true),
                    _ if keeps_focus || keeps_keys || loom_bridge::declines_press(self.0.id, Point { x: at[0], y: at[1] }) => (),
                    Some(field) => self.type_row(&[Input::Int(typing::FOCUS), Input::Int(field as i64), Input::Int(0)]),
                    None => self.focus(Input::Null, at, clicks, is_shifted),
                }
            }
            (1, 1) => _ = self.press_menu(at, modifiers),
            (2, 0) if hands.is_pressed.replace(false) => {
                let released = [Input::Int(control::RELEASE), x, y, Input::Null, Input::Bool(false), Input::Int(clicks.into())];
                self.give(at, flags(modifiers), None, &[Input::List(&released), Input::List(&drag(control::DRAG_END, at, modifiers))]);
                if hands.holds_body.replace(false) {
                    self.move_body(BODY_UP, at);
                }
                hands.look_anew();
                self.publish();
                self.offer_selection(hands.before_press.take(), clicks > 1 || is_shifted);
            }
            (1, 2) if cfg!(target_os = "linux") => self.paste_selection_at(at, self),
            (3, _) => self.leave(None),
            (4, _) => {
                if let Some(at) = hands.pointer.get().filter(|_| self.is_right_dragged()) {
                    self.drag_right(control::DRAG_END, at, modifiers);
                }
                hands.is_pressed.set(false);
                if hands.holds_body.replace(false) {
                    self.move_body(BODY_CANCEL, [0.; 2]);
                }
                self.touch([0.; 2], 0, &[Input::Int(control::CANCEL_PRESS), Input::Bool(button == 0)]);
            }
            _ => (),
        }
    }

    fn is_right_dragged(&self) -> bool {
        self.with(|page| page.is_right_dragged()) == Some(true)
    }

    fn drag_right(&self, kind: i64, at: [f64; 2], modifiers: u32) {
        self.touch(at, modifiers, &drag(kind, at, modifiers));
    }

    fn play_key(&self, name: &str, modifiers: u32) -> Option<bool> {
        let name = Input::Text(name);
        let answer = self.ask(&[Input::Text("gameKey"), name, Input::Int(modifiers.into())])?;
        let mut answer = Reader(&answer);
        let is_taken = answer.flag()?;
        if is_taken {
            self.changed();
        }
        if answer.flag() != Some(true) {
            return Some(is_taken);
        }
        if self.hand_over(&[name, Input::Bool(true)]) || is_taken {
            return Some(true);
        }
        self.ask(&[Input::Text("gameKey"), name, Input::Bool(false)]);
        Some(false)
    }

    fn offer(&self, name: &str, modifiers: u32) -> bool {
        let name = documented(name);
        self.play_key(name, modifiers).unwrap_or_else(|| self.route(name, modifiers))
    }

    fn route(&self, name: &str, modifiers: u32) -> bool {
        self.hand_over(&[Input::Text(name), Input::List(&held_names(modifiers)), Input::Bool(modifiers & HELD != 0)])
    }

    fn asks_field_key(&self, name: &str, modifiers: u32) -> bool {
        let Some(id) = self.with(|page| page.field_key_target().map(str::to_owned)).flatten() else { return false };
        self.offer_to("fieldKey", &[Input::Text(name), Input::Text(&id), Input::Bool(false), Input::List(&held_names(modifiers))])
    }

    fn takes_shortcut(&self, name: &str, modifiers: u32) -> bool {
        if modifiers & PLATFORM != 0 {
            return self.route(name, modifiers);
        }
        let shift = if modifiers & SHIFT != 0 { keyboard::SHIFT } else { 0 };
        let repeat = if modifiers & HELD != 0 { keyboard::REPEAT } else { 0 };
        let keys = Input::Int((keyboard::CONTROL | shift | repeat).into());
        self.touch([0.; 2], 0, &[Input::Int(typing::KEY), Input::Int(u16::MAX.into()), Input::Text(name), keys])
    }

    fn keeps_shortcuts(&self) -> bool {
        self.with(|page| page.keeps_shortcuts()) == Some(true)
    }

    pub(super) fn types_secret(&self) -> bool {
        field::is_secure() || self.tree().iter().any(|page| (page.0.hands.types.get() || page.focused().is_some()) && page.holds_secret())
    }

    fn focused(&self) -> Option<InstanceId> {
        self.with(|page| page.focused_identity()).flatten()
    }

    pub(super) fn release_held(&self) {
        for page in self.tree() {
            page.release_key(Input::Null);
        }
    }

    fn hand_over(&self, args: &[Input<'_>]) -> bool {
        self.offer_to("key", args)
    }

    fn offer_to(&self, handler: &str, args: &[Input<'_>]) -> bool {
        if self.read(|page| page.session.has_handler(handler)) != Some(true) {
            return false;
        }
        let earlier = self.0.calls.borrow().len();
        let is_done = self.send(&[Input::Int(commands::HANDLE), Input::Text(handler), Input::List(args)]);
        let is_passed = {
            let mut calls = self.0.calls.borrow_mut();
            let passed = (earlier..calls.len()).find(|&at| calls[at].name == "ui.pass");
            passed.map(|at| calls.remove(at)).is_some()
        };
        self.changed();
        is_done && !is_passed
    }

    pub(super) fn key(&self, name: &str, modifiers: u32) {
        self.press(name, modifiers, true);
    }

    fn press(&self, name: &str, modifiers: u32, asks: bool) {
        if !self.key_passes_look(name, modifiers) {
            return;
        }
        for page in self.tree() {
            let was_shown = page.with(|page| {
                let was_shown = page.tooltip().is_some();
                page.dismiss_tooltips();
                was_shown
            });
            if was_shown == Some(true) {
                window::loom_host_redraw();
            }
        }
        if !self.leads_keys().0 {
            if asks && !self.offers_key(KeyTurn::First, name, modifiers) {
                self.offers_key(KeyTurn::Second, name, modifiers);
            }
            return;
        }
        if self.has_popup() {
            return self.press_popup_key(name, modifiers);
        }
        if self.shows_menu() {
            return self.press_menu_key(name);
        }
        if asks && self.host_takes_key(KeyTurn::First, name, modifiers) {
            return;
        }
        let Some(typist) = self.hand_keys().0 else {
            if asks && !self.tree().iter().any(Self::keeps_shortcuts) && !self.host_takes_key(KeyTurn::Second, name, modifiers) {
                self.types_given_back(name, modifiers);
            }
            return;
        };
        if !matches!(name, "escape" | "tab") && self.keys_wait() {
            let is_command = modifiers & (CONTROL | COMMAND | PLATFORM) != 0 && modifiers & OPTION == 0;
            if asks && is_command && !self.tree().iter().any(Self::keeps_shortcuts) {
                self.host_takes_key(KeyTurn::Second, name, modifiers);
            }
            return;
        }
        let before = typist.selected_now();
        if Rc::ptr_eq(&typist.0, &self.0) {
            self.own_key(name, modifiers, None, asks);
        } else {
            typist.own_key(name, modifiers, Some(self), asks);
        }
        if name != "tab" {
            typist.offer_selection(before, false);
        }
    }

    fn own_key(&self, name: &str, modifiers: u32, outer: Option<&Self>, asks: bool) {
        let window = outer.unwrap_or(self);
        let host_types = window.host_types();
        let is_edit = matches!(name, "a" | "c" | "x" | "z");
        let editor = self.0.hands.editor.get();
        let host_takes = || asks && (!window.tree().iter().any(Self::keeps_shortcuts) && window.host_takes_key(KeyTurn::Second, name, modifiers)
            || editor.is_none() && window.types_given_back(name, modifiers));
        let letter = if name.len() == 1 { Input::Text(name) } else { Input::Null };
        let keys = MODIFIERS.iter().filter(|(mask, _)| modifiers & mask != 0).fold(0, |keys, (_, flag)| keys | i64::from(*flag));
        self.0.hands.keyed.set(matches!(name, "space" | "enter" | "menu").then(|| self.focused_middle()).flatten());
        if name == "menu" {
            if modifiers & HELD == 0 {
                self.open_menu_at_caret();
            }
            return;
        }
        if editor.is_none() && !host_types && name == "c" && modifiers & (CONTROL | COMMAND) != 0 && let Some(text) = loom_bridge::selected_text(self.0.id) {
            return self.copy(&text);
        }
        if is_shortcut(name, modifiers) && !((editor.is_some() || host_types) && is_edit)
            && !window.tree().iter().any(Self::keeps_shortcuts)
            && (self.takes_shortcut(name, modifiers) || outer.is_some_and(|outer| outer.takes_shortcut(name, modifiers)))
        {
            return;
        }
        if name == "escape" && window.tree().iter().any(|page| page.0.hands.is_pressed.get() && page.touch([0.; 2], 0, &[Input::Int(control::KEY), Input::Text(name)])) {
            return window.publish();
        }
        let asks_first = editor.is_some() || host_types || name == "escape" || modifiers & (CONTROL | OPTION | PLATFORM) != 0;
        let mut asked = 0;
        if asks_first {
            if host_takes() {
                return;
            }
            if editor.is_some() && name != "escape" && window.0.host.asked_document.take() {
                asked = DOCUMENT_ASKED;
            }
        }
        if editor.is_some_and(|editor| name != "tab" || editor.typing == Typing::Code)
            && (self.edit(asked, &[Input::Int(typing::KEY), Input::Text(name), letter, Input::Int(keys)]) || name != "tab")
        {
            return;
        }
        let outer = outer.filter(|_| editor.is_none());
        if name == "tab" {
            let held = self.focused();
            if asked == 0 && (editor.is_some() && self.asks_field_key(name, modifiers)
                    || self.has_pass() && self.offer(name, modifiers)
                    || outer.is_some_and(|outer| outer.has_pass() && outer.offer(name, modifiers)))
                || self.focused() != held
            {
                return;
            }
            if !asks_first && host_takes() {
                return;
            }
            let way = [Input::Int(control::TRAVERSE), Input::Bool(modifiers & SHIFT == 0)];
            self.edit(0, &[Input::Int(typing::UNMARK)]);
            self.give([0.; 2], 0, None, &[Input::List(&way), Input::List(&[Input::Int(control::REVEAL_FOCUS)])]);
            return self.publish();
        }
        let press = [Input::Int(control::KEY), Input::Text(name), Input::Bool(modifiers & HELD != 0)];
        let is_taken = self.ask(&[Input::Text("focusRoute"), Input::Null, Input::Text(name)]).is_some_and(|answer| answer.first() == Some(&1));
        if !is_taken && (documented(name) != name || LISTED.contains(&name)) && (self.offer(name, modifiers) || outer.is_some_and(|outer| outer.offer(name, modifiers))) {
            return;
        }
        if !asks_first && !is_taken && host_takes() {
            return;
        }
        if name == "enter" && !is_taken && self.take_return() {
            return;
        }
        if name == "escape" && !is_taken {
            self.touch([0.; 2], 0, &[Input::Int(control::ESCAPE), Input::Null]);
        } else {
            self.touch([0.; 2], modifiers, &press);
        }
        self.publish();
    }

    fn take_return(&self) -> bool {
        let handler = self.read(|page| page.session.meta_text("returnKey").map(str::to_owned)).flatten();
        handler.is_some_and(|handler| self.handle(&handler, &[]))
    }

    fn has_pass(&self) -> bool {
        self.read(|page| page.session.has_function("ui.pass")) == Some(true)
    }

    pub(super) fn writing(&self) -> [bool; 2] {
        let writer = self.tree().into_iter().find_map(|page| page.0.hands.editor.get().map(|editor| editor.typing != Typing::Text || !page.0.hands.shown.borrow().is_empty()));
        [writer.is_some(), writer == Some(true)]
    }

    pub(super) fn type_text(&self, edit: Edit<'_>) {
        let (is_open, is_moved) = self.leads_keys();
        if is_moved && edit.session & field::OWN != 0 && self.hand_keys().0.is_none_or(|page| page.0.hands.session.get() != edit.session) {
            return;
        }
        if !is_open {
            self.offers_text(&edit);
            return;
        }
        if self.has_popup() {
            return self.type_in_popup(edit.kind, edit.text);
        }
        if self.shows_menu() {
            match edit.kind {
                0 | REPEATED_TEXT => return self.type_in_menu(edit.text),
                PASTE => self.close_edits(),
                _ => (),
            }
        }
        let is_for_host = field::is_of_host(edit.session) || field::host_writes();
        if is_for_host && field::is_offered() && edit.kind == 0 && !edit.text.is_empty() && edit.text.chars().all(char::is_whitespace) {
            return self.press("space", 0, true);
        }
        let was_secret = self.types_secret();
        if is_for_host {
            let was_offered = field::is_offered();
            if self.host_takes_text(&edit) {
                return;
            }
            if was_offered {
                match self.opened_by_app(edit.kind, was_secret) {
                    None => return,
                    Some(Some(page)) => return page.own_typed(edit),
                    Some(None) => (),
                }
            }
            if !field::is_offered() {
                return;
            }
        }
        let (typist, is_moved) = self.hand_keys();
        let Some(typist) = typist else {
            if !is_for_host {
                self.host_takes_text(&edit);
            }
            return;
        };
        if !is_for_host && self.keys_wait() {
            return;
        }
        if is_moved {
            return typist.publish();
        }
        if typist.0.hands.editor.get().is_none() {
            if edit.session & field::OWN != 0 {
                return;
            }
            if !is_for_host {
                if self.host_takes_text(&edit) {
                    return;
                }
                match self.opened_by_app(edit.kind, was_secret) {
                    None => return,
                    Some(Some(page)) => return page.own_typed(edit),
                    Some(None) => (),
                }
            }
            if edit.kind == PASTE {
                return self.press("v", CONTROL | COMMAND | if edit.physical != 0 { SHIFT } else { 0 }, false);
            }
        }
        let mut edit = edit;
        if edit.kind == MARKED && self.shows_menu() && typist.0.hands.editor.get().is_some() {
            match edit.range.as_ref().and_then(|range| field::marked_again(range, edit.text)) {
                Some(kept) => edit.selected = edit.selected.or(Some(kept)),
                None => self.close_edits(),
            }
        }
        if Rc::ptr_eq(&typist.0, &self.0) {
            self.own_typed(edit);
        } else {
            typist.own_typed(edit);
        }
    }

    fn opened_by_app(&self, kind: u32, was_secret: bool) -> Option<Option<Self>> {
        if !matches!(kind, 0 | REPEATED_TEXT | MARKED) {
            return Some(None);
        }
        if !self.leads_keys().0 || self.has_popup() || self.shows_menu() {
            return None;
        }
        let Some(page) = self.hand_keys().0 else { return Some(None) };
        if self.keys_wait() {
            return None;
        }
        page.publish();
        if page.0.hands.editor.get().is_none() {
            return Some(None);
        }
        ((page.takes_back() || !was_secret) && (kind != MARKED || !self.types_secret())).then_some(Some(page))
    }

    fn takes_back(&self) -> bool {
        self.0.hands.editor.get().is_some_and(|editor| self.0.hands.left.take() == Some(editor.field))
    }

    pub(super) fn may_give_back(&self, name: &str) -> bool {
        matches!(name, "backspace" | "delete" | "enter" | "home" | "end") && self.tree().iter().any(|page| page.0.hands.left.get().is_some())
    }

    fn types_given_back(&self, name: &str, modifiers: u32) -> bool {
        if !self.may_give_back(name) {
            return false;
        }
        let Some(page) = self.hand_keys().0 else { return false };
        if self.has_popup() || self.shows_menu() || self.keys_wait() {
            return false;
        }
        page.publish();
        let is_given_back = page.takes_back();
        if is_given_back {
            page.own_key(name, modifiers, None, false);
        }
        is_given_back
    }

    fn own_typed(&self, edit: Edit<'_>) {
        let text = Input::Text(edit.text);
        let place = |range: Option<std::ops::Range<usize>>| range.map(|range| [range.start, range.end].map(|unit| Input::Int(unit as i64)));
        let range = place(edit.range);
        let range = range.as_ref().map_or(&[][..], |range| range);
        if self.0.hands.editor.get().is_none() {
            let mut typed = edit.text.chars();
            let is_letter = typed.next().is_some_and(char::is_alphanumeric) && typed.next().is_none();
            if is_letter && (edit.kind == 0 || edit.kind == REPEATED_TEXT) {
                let repeats = if edit.kind == 0 { 0 } else { HELD };
                self.play_key(&edit.text.to_lowercase(), repeats);
            }
            return;
        }
        match edit.kind {
            0 | REPEATED_TEXT => _ = self.edit(0, &[&[Input::Int(typing::TEXT), text], range].concat()),
            MARKED => {
                let end = Input::Int(edit.text.encode_utf16().count() as i64);
                let selected = place(edit.selected).unwrap_or([end, end]);
                self.edit(0, &[&[Input::Int(typing::MARKED), text], range, &selected].concat());
            }
            2 => _ = self.edit(0, &[Input::Int(typing::UNMARK)]),
            3 => _ = self.edit(0, &[&[Input::Int(typing::SELECT)], range].concat()),
            PASTE => _ = self.edit(0, &[Input::Int(typing::PASTE), text]),
            _ => (),
        }
    }
}

mod primary;

pub(super) fn touched() -> Option<Page> {
    running().inspect(Page::catch_up)
}

extern "C" fn mouse(kind: u32, x: f32, y: f32, button: u32, clicks: u32, modifiers: u32) {
    if let Some(page) = touched() {
        let told = match kind {
            SHOWN_MOVE => 0,
            SHOWN_PRESS => 1,
            kind => kind,
        };
        page.0.host.finger.set(false);
        if told == 1 {
            page.stop_wheel();
        }
        let was_looking = page.is_looking();
        let Some(at) = page.lead_pointer(told, [x.into(), y.into()], button) else { return };
        let id = super::super::panes::current();
        let is_bare = super::super::wm::is_bare(id);
        let on_ground = told == 1 && button == 0 && (is_bare || super::super::place::covers_title_bar(id)) && page.is_background(at);
        let drags = on_ground && is_bare;
        let is_taken = page.host_takes_pointer(told, at, button, clicks, modifiers);
        if told == 1 && button == 2 {
            page.0.hands.took_press.set(is_taken || page.has_popup() || page.shows_menu());
        }
        if is_taken {
            return;
        }
        let typed_over = page.host_types().then(|| page.selected_in_tree());
        page.pointer(told, at, button, clicks, modifiers);
        if typed_over.is_some_and(|before| page.selected_in_tree().is_some_and(|now| before.as_ref() != Some(&now))) {
            page.yield_typing();
        }
        if matches!(told, 1 | 2) {
            page.end_passed_press();
        }
        if !was_looking {
            page.begun_look(at);
        }
        if drags && !page.is_looking() {
            window::ask_background_drag();
        } else if on_ground && !page.is_looking() {
            page.pointer(2, at, button, clicks, modifiers);
            window::ask_move(clicks);
        }
    }
    if kind == SHOWN_PRESS && let Some(page) = running() {
        page.lift_row();
    }
}

extern "C" fn scroll(x: f32, y: f32, dx: f32, dy: f32, is_precise: bool, modifiers: u32) {
    let Some(page) = touched() else { return };
    let by = [dx.into(), dy.into()];
    match page.looked_over() {
        Some((page, at)) => page.turn_captured(at, by, is_precise),
        None => page.scroll([x.into(), y.into()], by, is_precise, modifiers),
    }
}

extern "C" fn glide(x: f32, y: f32, dx: f32, dy: f32) -> bool {
    let Some(page) = touched() else { return false };
    let by = [dx.into(), dy.into()];
    match page.looked_over() {
        Some((page, at)) => page.turn_captured(at, by, true),
        None => return page.glide([x.into(), y.into()], by),
    }
    true
}

extern "C" fn lift(x: f64, y: f64, _: window::LoomScrollState) -> bool {
    touched().is_some_and(|page| page.end_scroll([x, y]))
}

extern "C" fn scrolls_for_press(x: f32, y: f32) -> bool {
    touched().is_some_and(|page| {
        let is_held_off = page.is_looking() || page.0.hands.took_press.get() || page.has_popup() || page.shows_menu();
        !is_held_off && page.scrolls([x.into(), y.into()], false)
    })
}

extern "C" fn reset_scroll(is_started: bool, is_finger: bool, _: window::LoomScrollState) {
    if let Some(page) = touched() {
        if !page.host_takes_wheel(Turn::Cancelled, [0.; 2], [0.; 2], true, 0) {
            page.cancel_rolling();
        }
        page.begin_sweep(is_started, is_finger);
        page.0.host.finger.set(is_started && is_finger);
    }
}

extern "C" fn key(kind: u32, code: u32, modifiers: u32) {
    if kind == 0 && let (Some(page), Some(name)) = (touched(), window::key_name(code)) {
        page.stop_wheel();
        page.hear(Typed::Key { name, modifiers });
    } else if kind == 1 && let Some(page) = running() {
        page.host_takes_key(KeyTurn::Modifiers, "", modifiers);
    }
}

fn typed(edit: Edit<'_>) {
    if let Some(page) = touched() {
        let waits = matches!(edit.kind, 0 | REPEATED_TEXT) && edit.range.is_none() && !edit.text.is_empty() && page.is_led();
        if waits {
            let is_of_page = edit.session & field::OWN != 0 && (page.types_secret() || !page.is_covered());
            page.hear(Typed::Text { text: edit.text.to_owned(), is_repeated: edit.kind != 0, physical: edit.physical, session: if is_of_page { edit.session } else { 0 } });
        } else {
            page.type_text(edit);
        }
    }
}

fn asked(session: u32) -> Option<Page> {
    running()?.tree().into_iter().find(|page| page.0.hands.session.get() == session)
}

pub(in super::super) extern "C" fn rect(session: u32, start: u32, end: u32) -> LoomHostRect {
    if field::is_of_host(session) {
        return running().and_then(|page| page.host_place(session, start, end)).unwrap_or_default();
    }
    let found = asked(session).and_then(|page| {
        let answer = if start == NONE {
            page.editor(&[Input::Text("bounds")])
        } else {
            page.editor(&[Input::Int(start.into()), Input::Int(end.into())])
        };
        let frame = Reader(&answer?).frame()?;
        Some(page.0.hands.stand.get().map_or(frame, |stand| stand.out(frame)))
    });
    found.map_or_else(LoomHostRect::default, |frame| {
        let [x, y, w, h] = frame.map(|side| side as f32);
        LoomHostRect { x, y, w, h, found: true }
    })
}

pub(in super::super) extern "C" fn index(session: u32, x: f32, y: f32) -> u32 {
    if field::is_of_host(session) {
        return running().and_then(|page| page.host_index(session, x, y)).unwrap_or(NONE);
    }
    let found = asked(session).and_then(|page| {
        let at = [x.into(), y.into()];
        let [x, y] = match page.0.hands.stand.get() {
            Some(stand) => stand.into_page(at)?,
            None => at,
        };
        let answer = page.editor(&[Input::Double(x), Input::Double(y), Input::Null])?;
        Reader(&answer).count()
    });
    found.unwrap_or(NONE)
}

pub(super) fn hooks() -> window::Input {
    field::edit_with(typed, rect, index);
    window::loom_host_on_glide(glide);
    window::loom_host_on_lift(lift);
    window::loom_host_on_scroll_reset(reset_scroll);
    super::super::wheel_press::loom_host_on_wheel_press(scrolls_for_press);
    super::gestures::listen();
    super::drops::listen();
    super::access::listen();
    window::Input { mouse, scroll, key }
}
