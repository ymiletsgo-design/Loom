use super::{super::{access, door::lead_to_page, drag_out, field::{self, Edit, LoomHostRect}, text::private, window}, Call, Embedded, Input, Own, input::{COMMAND, CONTROL, OPTION, PASTE, PLATFORM, Reader}, Page, Program, RUNNING, View, hooks, panels, system::System, waiting::Waiting};
use loom_render::word_dust::HostedWord;
use std::{cell::{Cell, RefCell}, collections::HashMap};

thread_local! {
    static INVITED: RefCell<HashMap<u32, Page>> = RefCell::default();
}

const DESCRIBE: u8 = 1;
const ACT: u8 = 2;
const NOTICE: u8 = 3;
const GATHER: u8 = 4;
const OFFER: u8 = 5;
const PLACE: u8 = 6;
const INDEX: u8 = 7;
pub(super) const SCROLLED: u8 = 9;
const LET_GO: u8 = 10;
const SAID: u8 = 11;

const POINTER: u8 = 0;
const WHEEL: u8 = 1;
const KEY: u8 = 2;
const RELEASE: u8 = 3;
const TEXT: u8 = 4;
const MOVES_TEXT: u8 = 5;
const PAGE_TYPES: u8 = 6;
const PRESS_ANSWERED: u8 = 7;
pub(super) const DRAG: u8 = 8;
const PINCH: u8 = 9;
const COVERED: u8 = 10;

thread_local! {
    pub(super) static FIELD_KEEPS_FOCUS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

const KEEPS_FOCUS: u8 = 8;
const FIELD_IS_FOCUSED: u8 = 16;
const FIELD_HOLDS_TEXT: u8 = 32;
const FIELD_WAS_LEFT: u8 = 64;

const HAS_VIEWS: u8 = 1;
const IS_SHIELDED: u8 = 2;
const WAITS: u8 = 4;
const OPENED: u8 = 8;
const HOLDS_SECRETS: u8 = 16;

const TAKEN: u8 = 1;
const KEEPS: u8 = 2;
const TYPES: u8 = 4;
const ASKED_DOCUMENT: u8 = 8;
const CURSORS: u32 = 19;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Turn {
    First,
    Left,
    Ended,
    Cancelled,
    Glide,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum KeyTurn {
    First,
    Second,
    Modifiers,
}

#[derive(Default)]
pub(super) struct Host {
    keeps: Cell<bool>,
    pub(super) types: Cell<bool>,
    scrolls: Cell<bool>,
    hears: Cell<bool>,
    pub(super) took: Cell<bool>,
    glid: Cell<bool>,
    pub(super) finger: Cell<bool>,
    pub(super) asked_document: Cell<bool>,
    pub(super) cursor: Cell<Option<u32>>,
    pub(super) place: Cell<[f64; 2]>,
    pub(super) holds_cursor: Cell<bool>,
    offered: RefCell<Vec<String>>,
    pub(super) waiting: Waiting,
}

const PASSES_THROUGH: u8 = 1;
const READ_BY_HOST: u8 = 2;
const ASKS_HOST: u8 = 16;

const LIFTED: u8 = 0;
const VIEW: u8 = 1;
const SCROLL: u8 = 2;
const PRESENTED: u8 = 3;
const BLINK: u8 = 4;
const DUST: u8 = 5;
const SOUND: u8 = 6;

#[derive(Default)]
pub(super) struct Planes {
    taken: f64,
    list: Vec<(String, Plane)>,
}

enum Plane {
    Lifted(u64),
    Raised(u64, Option<i64>),
    Presented { page: u64, root: i64, origin: [f64; 2], is_foreground: bool },
    Blink { color: u32, first: f64, interval: f64 },
    Dust { size: [f64; 2], color: u32, time: f64, is_frozen: bool, words: Vec<HostedWord> },
    Sound(u64),
}

impl Plane {
    fn read(answer: &mut Reader<'_>) -> Option<Self> {
        Some(match answer.byte()? {
            LIFTED => Self::Lifted(answer.whole()? as u64),
            VIEW => Self::Raised(answer.whole()? as u64, None),
            SCROLL => Self::Raised(answer.whole()? as u64, Some(answer.whole()?)),
            PRESENTED => Self::Presented { page: answer.whole()? as u64, root: answer.whole()?, origin: answer.pair()?, is_foreground: answer.flag()? },
            BLINK => {
                let color = answer.count()?;
                let [first, interval] = answer.pair()?;
                Self::Blink { color, first, interval }
            }
            DUST => {
                let (size, color, time) = (answer.pair()?, answer.count()?, answer.number()?);
                let is_frozen = answer.flag()?;
                let count = answer.count()?;
                let word = |answer: &mut Reader<'_>| {
                    let ([x, y], [width, height], births) = (answer.pair()?, answer.pair()?, answer.number()?);
                    let (stream, [from, until]) = (answer.whole()? as u64, answer.pair()?);
                    Some(HostedWord { rect: [x, y, width, height], births, stream, from, until })
                };
                let words = (0..count).map(|_| word(answer)).collect::<Option<_>>()?;
                Self::Dust { size, color, time, is_frozen, words }
            }
            SOUND => Self::Sound(answer.whole()? as u64),
            _ => return None,
        })
    }
}

struct Guest;

impl Program for Guest {
    fn event(&mut self, _: &Page, _: &str, _: &[Input<'_>]) {}

    fn call(&mut self, _: &Page, _: Call, _: &str, _: &[Input<'_>]) {}
}

pub fn swap(kept: &mut Option<Page>) {
    let is_guest = RUNNING.with_borrow_mut(|page| {
        std::mem::swap(page, kept);
        page.as_ref().is_some_and(|page| page.0.is_guest)
    });
    if lead_to_page(is_guest) != is_guest && is_guest {
        window::answer_with(hooks());
    }
}

pub fn invite(window: u32, id: u64, size: [f32; 2]) -> bool {
    let Some(page) = Page::seat(id, size, false) else { return false };
    drop(INVITED.with_borrow_mut(|invited| invited.insert(window, page)));
    true
}

pub fn uninvite(window: u32) {
    drop(INVITED.with_borrow_mut(|invited| invited.remove(&window)));
}

pub fn enter(window: u32) {
    let mut page = INVITED.with_borrow_mut(|invited| invited.remove(&window));
    #[cfg(feature = "capture")]
    if window::CAPTURING.get() && let Some(guest) = &page {
        guest.0.view.set(View { is_capturing: true, ..guest.0.view.get() });
    }
    if page.is_some() {
        swap(&mut page);
    }
}

pub fn leave() {
    if RUNNING.with_borrow(|page| page.as_ref().is_some_and(|page| page.0.is_guest)) {
        field::forget_host();
        swap(&mut None);
    }
}

impl Page {
    fn seat(id: u64, size: [f32; 2], is_inner: bool) -> Option<Self> {
        let slots = loom_bridge::seat_page(id)?;
        let panels = panels(None);
        let [reduces_transparency, blurs] = panels.drawn(false);
        let view = View {
            size: size.map(f64::from), scale: 1., now: 0., is_dark: false, is_right_to_left: false, is_fixture: false, is_capturing: false,
            is_active: true, is_key: true, reduces_transparency, blurs, is_spoken: false, reduces_motion: false, forbids_selection: false,
        };
        let own = Own { background: None, panels, menu: None, program: Box::new(Guest), is_inner };
        let page = Self::new((id, slots), view, own, true);
        page.look_as_told();
        page.with(|page| page.set_keeps_tooltip(true));
        page.with(|page| page.set_heeds_focus_calls(true));
        Some(page)
    }

    fn stirred(&self) -> u64 {
        const SPREAD: u64 = 0x100_0000_01b3;
        let own = self.with(|page| page.revision().ok()).flatten().unwrap_or_default();
        self.0.inner.borrow().iter().fold(own, |sum, held| sum.wrapping_mul(SPREAD).wrapping_add(held.page.stirred()))
    }

    pub(super) fn is_stirred(&self) -> bool {
        let holds = || self.0.has_views.get() || self.0.holds_secrets.get() || !self.0.inner.borrow().is_empty();
        self.0.is_guest && (loom_bridge::stirs(self.0.id) != self.0.stirs.get() || holds() && self.0.gathered.get() != Some(self.stirred()))
    }

    pub(super) fn gather(&self) {
        if self.follow_focus_calls(false) && let Some(typist) = self.hand_keys().0 {
            typist.publish();
        }
        let stirs = loom_bridge::stirs(self.0.id);
        let was_stirred = self.0.stirs.replace(stirs) != stirs || !self.0.is_inner && window::follows_link();
        if !self.0.is_guest || !was_stirred && self.0.gathered.get() == Some(self.stirred()) {
            if self.0.is_guest {
                loom_bridge::ask_children(self.0.id, vec![LET_GO]);
            }
            self.follow_host_editor();
            return;
        }
        if was_stirred || self.0.gathered.get().is_none() || self.0.has_views.get() || self.0.holds_secrets.get() || !self.0.inner.borrow().is_empty() || !loom_bridge::inner_slots(self.0.id).is_empty() {
            let drawn = self.revision();
            let view = self.0.view.get();
            let told = [view.size[0], view.size[1], view.scale, view.now].map(f64::to_le_bytes).concat();
            let answer = loom_bridge::ask_children(self.0.id, [&[GATHER][..], &told].concat());
            let is_open = answer.and_then(|answer| self.take_children(Reader(&answer)));
            self.0.is_shielded.set(is_open != Some(true));
            self.follow_host_editor();
            if self.revision() != drawn {
                self.render();
            }
        } else {
            loom_bridge::ask_children(self.0.id, vec![LET_GO]);
        }
        self.0.gathered.set(Some(self.stirred()));
    }

    pub(super) fn describe_view(&self, slot: &str, [x, y, width, height]: [f64; 4], waits: bool) -> Vec<(u64, u32)> {
        if !self.0.is_guest || !(self.0.has_views.get() || self.is_read_by_host(slot)) {
            return Vec::new();
        }
        let first = access::told();
        let area = [x, y, width, height].map(f64::to_le_bytes).concat();
        loom_bridge::ask_children(self.0.id, [&[DESCRIBE, waits.into()], &*area, slot.as_bytes()].concat());
        if waits { Vec::new() } else { access::told_after(first) }
    }

    pub(super) fn act_on_view(&self, id: u64, part: u32, action: u32, value: f64, text: &str) {
        loom_bridge::ask_children(self.0.id, [&[ACT][..], &id.to_le_bytes(), &part.to_le_bytes(), &action.to_le_bytes(), &value.to_le_bytes(), text.as_bytes()].concat());
    }

    pub(super) fn describe_said(&self) {
        if self.0.is_guest {
            loom_bridge::ask_children(self.0.id, vec![SAID]);
        }
    }

    pub(super) fn notice(&self) -> String {
        let told = loom_bridge::ask_children(self.0.id, vec![NOTICE]).filter(|_| self.0.is_guest);
        told.and_then(|text| String::from_utf8(text).ok()).unwrap_or_default()
    }

    fn ask_host(&self, kind: u8, told: &[u8]) -> bool {
        let host = &self.0.host;
        (self.0.has_views.get() || host.keeps.get() || host.types.get()) && self.ask_app(kind, told)
    }

    pub(super) fn ask_app(&self, kind: u8, told: &[u8]) -> bool {
        let host = &self.0.host;
        if !self.is_led() {
            return false;
        }
        let answer = loom_bridge::ask_children(self.0.id, [&[OFFER, kind], told].concat());
        let (flags, cursor) = match answer.as_deref() {
            Some(&[flags @ 0..=7]) => (flags, None),
            Some(&[flags @ 8..=15]) if kind == KEY || kind == WHEEL || kind == POINTER => (flags, None),
            Some(&[flags @ 0..=15, a, b, c, d]) if kind == POINTER && u32::from_le_bytes([a, b, c, d]) < CURSORS => (flags, Some(u32::from_le_bytes([a, b, c, d]))),
            _ => (0, None),
        };
        host.keeps.set(flags & KEEPS != 0);
        host.types.set(flags & TYPES != 0);
        host.asked_document.set(flags & ASKED_DOCUMENT != 0);
        self.follow_host_editor();
        if kind == POINTER {
            host.cursor.set(cursor);
            FIELD_KEEPS_FOCUS.set(flags & KEEPS_FOCUS != 0);
        }
        flags & TAKEN != 0
    }

    fn follow_host_editor(&self) {
        if self.is_led() && field::host_began() {
            self.rest();
            self.hand_keys();
            field::leave_to_host();
        }
    }

    pub(super) fn tell_typing(&self, page: u64, editor: Option<[i64; 2]>) {
        if editor.is_some() {
            field::host_began();
        }
        self.ask_app(PAGE_TYPES, &[&page.to_le_bytes()[..], &editor.map_or(Vec::new(), |editor| editor.map(i64::to_le_bytes).concat())].concat());
    }

    pub(super) fn yield_typing(&self) {
        #[cfg(test)]
        window::note_asked("yield");
        self.ask_app(PAGE_TYPES, &[0; 24]);
    }

    pub(super) fn host_place(&self, session: u32, start: u32, end: u32) -> Option<LoomHostRect> {
        let told = [session, start, end].map(u32::to_le_bytes).concat();
        let answer = loom_bridge::ask_children(self.0.id, [&[PLACE][..], &told].concat()).filter(|_| self.is_led())?;
        let mut answer = Reader(&answer);
        let [x, y] = answer.pair()?;
        let [w, h] = answer.pair()?;
        Some(LoomHostRect { x: x as f32, y: y as f32, w: w as f32, h: h as f32, found: true })
    }

    pub(super) fn host_index(&self, session: u32, x: f32, y: f32) -> Option<u32> {
        let told = [&session.to_le_bytes()[..], &[x, y].map(|side| f64::from(side).to_le_bytes()).concat()].concat();
        let answer = loom_bridge::ask_children(self.0.id, [&[INDEX][..], &told].concat()).filter(|_| self.is_led())?;
        Reader(&answer).count()
    }

    pub(super) fn is_led(&self) -> bool {
        self.0.is_guest && !self.0.is_inner
    }

    pub(super) fn host_types(&self) -> bool {
        self.0.host.types.get() || field::host_writes()
    }

    pub(super) fn learn(&self) {
        if self.is_led() && loom_bridge::stirs(self.0.id) != self.0.stirs.get() {
            self.gather();
            self.0.gathered.set(None);
            window::loom_host_redraw();
        }
    }

    pub(super) fn host_moves_text(&self) -> bool {
        self.ask_app(MOVES_TEXT, &[])
    }

    fn app_keys(&self) -> (u64, Option<Option<[u64; 2]>>) {
        if !self.is_led() {
            return (0, None);
        }
        let answer = loom_bridge::ask_children(self.0.id, vec![OFFER, COVERED]);
        let Some((&flags @ 0..=15, pages)) = answer.as_deref().and_then(<[u8]>::split_first) else { return (0, Some(None)) };
        let (pages, rest) = pages.as_chunks::<8>();
        let pages = pages.iter().copied().map(u64::from_le_bytes).collect::<Vec<_>>();
        let (focus, modal) = match pages[..] {
            [] => (0, None),
            [focus] => (focus, None),
            [focus, root] => (focus, Some([root, root])),
            [focus, root, entry] => (focus, Some([root, entry])),
            _ => return (0, Some(None)),
        };
        (focus, (!rest.is_empty() || flags & TAKEN != 0).then_some(modal.filter(|_| rest.is_empty())))
    }

    pub(super) fn is_covered(&self) -> bool {
        self.app_keys().1.is_some()
    }

    pub(super) fn leads_keys(&self) -> (bool, bool) {
        let (focus, cover) = self.app_keys();
        let is_new = focus != self.0.hands.app_focus.get();
        if cover.is_none() && !(focus != 0 && is_new) && self.0.hands.lent.get().is_none() {
            self.0.hands.app_focus.set(focus);
            return (true, false);
        }
        let of_tree = |id: u64| self.tree().into_iter().find(|page| page.0.id == id);
        let within = |roots: &[u64], page: &Self| roots.iter().filter_map(|&root| of_tree(root)).any(|root| root.tree().iter().any(|held| held.0.id == page.0.id));
        let typist = self.hand_keys().0;
        let was = typist.as_ref().map(|typist| typist.0.id);
        let focused = of_tree(focus).filter(|_| is_new);
        if focus == 0 || focused.is_some() {
            self.0.hands.app_focus.set(focus);
        }
        let mut is_open = true;
        match cover {
            None => {
                if let Some([entry, from]) = self.0.hands.lent.take()
                    && typist.as_ref().is_none_or(|typist| within(&[entry], typist))
                {
                    self.0.hands.types.set(true);
                    self.hand_to(&of_tree(from).unwrap_or_else(|| self.clone()));
                }
                if let Some(page) = focused {
                    self.hand_to(&page);
                }
            }
            Some(Some([root, entry])) => {
                let inside = |page: &Self| within(&[root, entry], page);
                let modal = focused.filter(&inside).or_else(|| if typist.as_ref().is_some_and(&inside) { None } else { of_tree(entry).or_else(|| of_tree(root)) });
                if let Some(modal) = modal {
                    let from = self.0.hands.lent.take().map(|[_, from]| from).or(was);
                    self.0.hands.lent.set(Some([entry, from.unwrap_or(self.0.id)]));
                    self.hand_to(&modal);
                }
                is_open = self.hand_keys().0.is_some_and(|typist| inside(&typist));
            }
            Some(None) => is_open = false,
        }
        let is_moved = cover.is_some() || was != self.hand_keys().0.map(|typist| typist.0.id);
        (is_open, is_moved)
    }

    fn withholds_letters(&self) -> bool {
        !field::host_writes() && self.tree().iter().any(|page| page.0.hands.editor().is_some() || page.with(|page| page.focused_identity().is_some()) != Some(false))
    }

    fn notes_offer(&self, name: String) {
        let mut offered = self.0.host.offered.borrow_mut();
        if !offered.contains(&name) {
            offered.push(name);
        }
    }

    pub(super) fn host_takes_key(&self, turn: KeyTurn, name: &str, modifiers: u32) -> bool {
        if !self.is_led() {
            return false;
        }
        let is_written = name.chars().count() == 1 || matches!(name, "space" | "backspace" | "delete");
        let is_command = modifiers & (CONTROL | COMMAND | PLATFORM) != 0 && modifiers & OPTION == 0;
        if is_written && !is_command && self.withholds_letters() {
            return false;
        }
        self.offers_key(turn, name, modifiers)
    }

    pub(super) fn offers_key(&self, turn: KeyTurn, name: &str, modifiers: u32) -> bool {
        if turn != KeyTurn::Modifiers {
            self.notes_offer(name.to_owned());
        }
        let [is_focused, holds_text] = self.writing();
        let is_second = turn == KeyTurn::Second;
        let turn = turn as u8 | if is_focused { FIELD_IS_FOCUSED } else { 0 } | if holds_text { FIELD_HOLDS_TEXT } else { 0 }
            | if is_second && self.may_give_back(name) { FIELD_WAS_LEFT } else { 0 };
        self.ask_app(KEY, &[&[turn][..], &modifiers.to_le_bytes(), name.as_bytes()].concat())
    }

    pub(super) fn host_takes_text(&self, edit: &Edit<'_>) -> bool {
        let is_of_host = field::is_of_host(edit.session);
        if !self.is_led() || edit.text.is_empty() && !is_of_host || self.withholds_letters() {
            return false;
        }
        self.offers_text(edit)
    }

    pub(super) fn offers_text(&self, edit: &Edit<'_>) -> bool {
        if edit.session & field::OWN != 0 {
            return false;
        }
        let is_of_host = field::is_of_host(edit.session);
        if edit.kind != PASTE && !is_of_host {
            self.notes_offer(edit.text.to_lowercase());
        }
        let [(start, end), (from, to)] = [&edit.range, &edit.selected].map(|range| field::ends(range.clone()));
        let told = [edit.kind, edit.physical, edit.session, start, end, from, to].map(u32::to_le_bytes).concat();
        self.ask_app(TEXT, &[&told, edit.text.as_bytes()].concat())
    }

    pub(super) fn host_hears_release(&self, name: &str, physical: u32) {
        let is_offered = {
            let mut offered = self.0.host.offered.borrow_mut();
            let at = offered.iter().position(|offered| offered == name);
            at.map(|at| offered.swap_remove(at)).is_some()
        };
        if is_offered {
            self.ask_app(RELEASE, &[&physical.to_le_bytes()[..], name.as_bytes()].concat());
        }
    }

    pub(super) fn host_takes_pointer(&self, kind: u32, at: [f64; 2], button: u32, clicks: u32, modifiers: u32) -> bool {
        let host = &self.0.host;
        FIELD_KEEPS_FOCUS.set(false);
        let before = host.cursor.take();
        if !host.keeps.get() && (self.has_popup() || self.shows_menu()) || button == 3 && field::composes() {
            return false;
        }
        let carries = kind == 0 && drag_out::holds_text();
        let kind = if carries { 3 } else { kind };
        let told = [kind, button, clicks, modifiers].map(u32::to_le_bytes).concat();
        let is_taken = self.ask_host(POINTER, &[told, at.map(f64::to_le_bytes).concat()].concat());
        host.place.set(at);
        host.cursor.set(host.cursor.get().filter(|_| kind < 3));
        if host.cursor.get() != before {
            window::loom_host_redraw();
        }
        if is_taken && !carries && self.0.hands.pointer.get().is_some() && !self.0.hands.is_pressed.get() {
            self.leave_all(None);
        }
        if is_taken && let Some(typist) = self.hand_keys().0 {
            typist.publish();
        }
        is_taken && !carries
    }

    pub(super) fn host_takes_pinch(&self, is_rotation: bool, phase: u32, at: [f64; 2], amount: f64) -> bool {
        if self.has_popup() || self.shows_menu() {
            return false;
        }
        #[cfg(test)]
        window::note_asked(&format!("pinch {is_rotation} {phase} {at:?} {amount}"));
        let told = [&[u8::from(is_rotation), phase as u8][..], &[at[0], at[1], amount].map(f64::to_le_bytes).concat()].concat();
        self.ask_host(PINCH, &told)
    }

    pub(super) fn end_passed_press(&self) {
        self.ask_host(PRESS_ANSWERED, &[]);
    }

    pub(super) fn host_takes_wheel(&self, turn: Turn, at: [f64; 2], by: [f64; 2], is_precise: bool, modifiers: u32) -> bool {
        let is_end = matches!(turn, Turn::Ended | Turn::Cancelled);
        let is_finger = is_precise && if is_end { self.0.host.finger.take() } else { self.0.host.finger.get() };
        if is_end {
            if !self.0.host.scrolls.take() { return false; }
        } else if self.has_popup() || self.shows_menu() {
            return false;
        }
        let is_first_step = if turn == Turn::Glide { !self.0.host.glid.replace(by != [0.; 2]) } else { is_finger && turn == Turn::First };
        let told = [&[turn as u8, u8::from(is_precise) | u8::from(is_first_step) << 1][..], &modifiers.to_le_bytes(), &[at, by].concat().into_iter().flat_map(f64::to_le_bytes).collect::<Vec<_>>()].concat();
        let is_taken = self.ask_host(WHEEL, &told);
        if turn == Turn::First {
            self.0.host.hears.set(self.0.host.asked_document.take());
            self.0.host.took.set(is_taken && is_precise);
            self.0.host.glid.set(false);
        }
        if turn == Turn::First && is_precise && (is_taken || is_finger) {
            self.0.host.scrolls.set(true);
        }
        is_taken
    }

    pub(super) fn host_takes_glide(&self, at: [f64; 2], by: [f64; 2]) -> bool {
        let is_end = by == [0.; 2];
        if !(if is_end { self.0.host.glid.get() } else { self.0.host.hears.get() }) {
            return false;
        }
        let is_taken = self.host_takes_wheel(Turn::Glide, at, by, true, 0);
        if !is_taken {
            self.0.host.glid.set(false);
        }
        is_taken && !is_end
    }

    fn revision(&self) -> Option<u64> {
        self.read(|page| page.session.revision())
    }

    fn take_children(&self, mut answer: Reader<'_>) -> Option<bool> {
        let count = answer.count()?;
        let child = |answer: &mut Reader<'_>| {
            let (slot, id) = (answer.text()?, answer.whole()? as u64);
            let kind @ (0..=3 | 16..=19) = answer.byte()? else { return None };
            Some((slot, id, kind, answer.whole()? as u64))
        };
        let children = (0..count).map(|_| child(&mut answer)).collect::<Option<Vec<_>>>()?;
        let [flags @ (0..=11 | 16..=27)] = answer.take()? else { return None };
        let count = answer.count()?;
        let list = (0..count).map(|_| Some((answer.text()?, Plane::read(&mut answer)?))).collect::<Option<Vec<_>>>()?;
        self.0.has_views.set(flags & HAS_VIEWS != 0);
        self.0.holds_secrets.set(flags & HOLDS_SECRETS != 0);
        if !self.0.is_inner {
            self.0.host.waiting.follow(flags & WAITS != 0, flags & OPENED != 0, self.0.view.get().now);
        }
        *self.0.planes.borrow_mut() = Planes { taken: self.0.view.get().now, list };
        self.seat_children(children);
        if !answer.0.is_empty() {
            loom_bridge::take_packet(self.0.id, answer.0);
        }
        Some(flags & IS_SHIELDED == 0)
    }

    pub(super) fn name_children(&self, inner: &[(String, Self)]) {
        let planes = self.0.planes.borrow();
        let since = self.0.view.get().now - planes.taken;
        for (slot, plane) in &planes.list {
            let Some(name) = field::sanitized_c_box(slot) else { continue };
            match plane {
                &Plane::Blink { color, first, interval } => window::loom_host_page_blink(name.as_ref(), color, first, interval),
                Plane::Dust { size: [width, height], color, time, is_frozen, words } => {
                    let time = if *is_frozen { *time } else { time + since };
                    for &HostedWord { rect: [x, y, w, h], births, stream, from, until } in words {
                        window::loom_host_page_dust(name.as_ref(), *width, *height, *color, time, x, y, w, h, births, stream, from, until, *is_frozen);
                    }
                }
                _ => {}
            }
        }
        for (name, page) in inner {
            let Some(name) = field::sanitized_c_box(name) else { continue };
            window::loom_host_page_child(name.as_ref(), page.0.id, 0, false);
            if name.to_str().starts_with('\u{1f}') {
                continue;
            }
            for (slot, plane) in &planes.list {
                let part = match *plane {
                    Plane::Lifted(owner) if owner == page.0.id => 1,
                    Plane::Raised(owner, scroll) if owner == page.0.id => {
                        let question = [Input::Text("raisedPart"), scroll.map_or(Input::Null, Input::Int)];
                        page.ask(&question).and_then(|answer| answer.first().copied()).unwrap_or_default()
                    }
                    _ => 0,
                };
                if let Some(name) = field::sanitized_c_box(&format!("\u{1e}{}:{part}:{slot}", page.0.id)).filter(|_| part != 0) {
                    window::loom_host_page_child(name.as_ref(), 0, 0, false);
                }
            }
        }
        for (slot, plane) in &planes.list {
            let &Plane::Sound(page) = plane else { continue };
            if let Some(name) = field::sanitized_c_box(&format!("\u{1f}{}:{slot}", self.0.id)) {
                window::loom_host_page_child(name.as_ref(), page, 0, true);
            }
        }
        let mut presented: Vec<_> = planes.list.iter().filter(|(_, plane)| matches!(plane, Plane::Presented { .. })).collect();
        presented.sort_by(|(one, _), (other, _)| other.cmp(one));
        for (slot, plane) in presented {
            let &Plane::Presented { page, root, origin: [x, y], is_foreground } = plane else { continue };
            let frame = loom_bridge::ask_page(page, &[Input::Text("rect"), Input::Int(root)]);
            let at = frame.and_then(|frame| Reader(&frame).pair());
            if let (Some(name), Some([left, top])) = (field::sanitized_c_box(slot), at) {
                window::loom_host_page_presented_scene(name.as_ref(), page, root as u64, x, y, left, top, is_foreground);
            }
        }
    }

    fn seat_children(&self, children: Vec<(String, u64, u8, u64)>) {
        let mut left = self.0.inner.take();
        let mut held = Vec::new();
        for (slot, id, kind, parent) in children {
            let old = left.iter().position(|old| old.page.0.id == id).map(|at| left.swap_remove(at).page);
            let size = self.0.view.get().size.map(|side| side as f32);
            if let Some(page) = old.or_else(|| Self::seat(id, size, true)) {
                let [passes_through, is_read_by_host, asks] = [PASSES_THROUGH, READ_BY_HOST, ASKS_HOST].map(|told| kind & told != 0);
                if is_read_by_host {
                    page.tree().iter().for_each(|page| drop(page.0.described.take()));
                }
                held.push(Embedded { slot, passes_through, asks, parent, closes_with_slot: false, is_read_by_host, page });
            }
        }
        self.0.inner.replace(held);
        left.iter().for_each(|held| held.page.leave_the_window());
    }

    pub(super) fn keep_private_text(&self) -> bool {
        if !self.0.is_guest {
            return false;
        }
        let is_leaving = private::holds(self.0.id) && self.ask(&[Input::Text("leaving")]).is_some_and(|answer| answer.first() == Some(&1));
        private::loom_text_private_end_frame(self.0.id, self.0.view.get().now, !self.0.is_inner, is_leaving)
    }

    pub(super) fn end_undrawn_text(&self, now: f64, drawn: &[u64]) -> bool {
        let own: Vec<_> = self.tree().iter().map(|page| page.0.id).collect();
        self.is_led() && private::end_undrawn(now, |page| drawn.contains(&page) || loom_bridge::is_seated(page) && !own.contains(&page))
    }

    pub(super) fn look_as_told(&self) {
        let told = loom_bridge::with_page_surface(self.0.id, |surface| {
            (surface.right_to_left, System { is_dark: surface.dark, reduces_motion: surface.reduces_motion, reduces_transparency: surface.reduces_transparency })
        });
        let Some((is_right_to_left, system)) = told else { return };
        self.0.system.set(system);
        self.0.view.set(View { is_dark: system.is_dark, is_right_to_left, reduces_motion: system.reduces_motion, ..self.0.view.get() });
    }
}
