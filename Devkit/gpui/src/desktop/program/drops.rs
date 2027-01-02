use super::{super::{drops, held_keys}, Asks, Input, Page, Point, guest::DRAG, input::{Reader, point}, running, waiting::Typed};
use loom_bridge::commands::typing;

const FILES: i64 = 1;
const IMAGE: i64 = 2;
const TEXT: i64 = 4;

const MOVED: u32 = 0;
const LANDED: u32 = 1;
const LEFT: u32 = 2;

#[derive(Default)]
pub(super) struct Dropped {
    kinds: i64,
    paths: Vec<String>,
    text: String,
    picture: Option<(String, Vec<u8>)>,
}

impl Page {
    fn drag(&self, kind: u32, at: [f64; 2]) {
        let mut told = Vec::new();
        let taken = (kind != MOVED).then(|| self.0.hands.dropped.take());
        let held = self.0.hands.dropped.borrow();
        let dropped = taken.as_ref().unwrap_or(&held);
        match kind {
            _ if self.offers_app(kind, at, dropped) => self.drag_leave(dropped, &mut told),
            MOVED => _ = self.drag_over(at, dropped, &mut told),
            LANDED => self.land(at, dropped, &mut told),
            _ => self.drag_leave(dropped, &mut told),
        }
        drop(held);
        told.iter().for_each(Self::changed);
    }

    fn land(&self, at: [f64; 2], dropped: &Dropped, told: &mut Vec<Self>) {
        let Dropped { kinds, paths, text, picture } = dropped;
        let text = (*kinds & TEXT != 0).then_some(text.as_str());
        let picture = picture.as_ref().map(|(kind, bytes)| (kind.as_str(), bytes.as_slice()));
        let is_written = paths.is_empty() && self.drag_over(at, dropped, told) && drops::write_board(text, picture);
        self.drag_land(at, dropped, told);
        if is_written {
            drops::write_board(None, None);
        }
    }

    fn offers_app(&self, kind: u32, at: [f64; 2], Dropped { kinds, paths, text, .. }: &Dropped) -> bool {
        let text = (kind != LEFT && *kinds == TEXT && paths.is_empty()).then_some(text.as_bytes());
        let phase = if text.is_some() { kind } else { LEFT };
        let told = [&[phase as u8][..], &at.map(f64::to_le_bytes).concat(), text.unwrap_or_default()].concat();
        self.ask_app(DRAG, &told) && text.is_some()
    }

    fn shields(&self, [x, y]: [f64; 2], kinds: i64) -> bool {
        let [width, height] = self.0.view.get().size;
        let area = [0., 0., width, height].map(Input::Double);
        let Some(answer) = self.ask(&[&[Input::Text("dropShield")][..], &area].concat()) else { return false };
        let mut answer = Reader(&answer);
        let is_kind = answer.byte().is_some_and(|shielded| i64::from(shielded) & kinds != 0);
        let frame = answer.pair().zip(answer.pair());
        is_kind && frame.is_some_and(|([left, top], [width, height])| (left..left + width).contains(&x) && (top..top + height).contains(&y))
    }

    fn drag_over(&self, at: [f64; 2], dropped: &Dropped, told: &mut Vec<Self>) -> bool {
        if self.0.inner.borrow().is_empty() {
            return self.give_drop("over", at, dropped, told);
        }
        let [x, y] = at;
        self.forget_heard();
        self.ask_views(Point { x, y }, Asks::Drag);
        let offers = self.0.holder.borrow_mut().drag(Point { x, y }, |slot| self.held_in(slot));
        let is_shielded = self.shields(at, dropped.kinds);
        let mut is_kept = false;
        let taker = offers.into_iter().filter(|offer| !is_shielded || offer.page == self.0.id).find(|offer| {
            let at = [offer.at.x, offer.at.y];
            if offer.page == self.0.id {
                return self.give_drop("over", at, dropped, told);
            }
            if is_kept {
                return false;
            }
            let Some(page) = self.held(offer.page) else { return false };
            let is_taken = page.drag_over(at, dropped, told);
            let covers = self.0.inner.borrow().iter().any(|held| held.page.0.id == offer.page && !held.passes_through);
            is_kept = !is_taken && covers && page.ask(&[Input::Text("takesDrops")]).is_some_and(|answer| answer.first() == Some(&1));
            is_taken
        }).map(|offer| offer.page);
        let left = self.0.holder.borrow_mut().drag_taken(taker);
        if left == Some(self.0.id) {
            self.give_drop("leave", at, dropped, told);
        } else if let Some(page) = left.and_then(|handle| self.held(handle)) {
            page.drag_leave(dropped, told);
        }
        taker.is_some()
    }

    fn drag_land(&self, at: [f64; 2], dropped: &Dropped, told: &mut Vec<Self>) -> bool {
        if self.0.inner.borrow().is_empty() {
            if self.0.is_inner && !dropped.text.is_empty() {
                self.give_drop("leave", at, &Dropped { kinds: dropped.kinds, ..Dropped::default() }, told);
            }
            return self.give_drop("land", at, dropped, told);
        }
        self.leave_lost_drag(told);
        let [x, y] = at;
        let offers = self.0.holder.borrow_mut().drop_offers(Point { x, y }, |slot| self.held_in(slot));
        let is_shielded = self.shields(at, dropped.kinds);
        offers.into_iter().filter(|offer| !is_shielded || offer.page == self.0.id).any(|offer| {
            let at = [offer.at.x, offer.at.y];
            if offer.page == self.0.id {
                return self.give_drop("land", at, dropped, told);
            }
            self.held(offer.page).is_some_and(|page| page.drag_land(at, dropped, told))
        })
    }

    fn drag_leave(&self, dropped: &Dropped, told: &mut Vec<Self>) {
        let taker = self.0.holder.borrow_mut().drag_ended();
        match taker.and_then(|handle| self.held(handle)) {
            Some(page) => page.drag_leave(dropped, told),
            None => _ = self.give_drop("leave", [0.; 2], dropped, told),
        }
    }

    pub(super) fn leave_lost_drag(&self, told: &mut Vec<Self>) {
        let lost = self.0.holder.borrow_mut().drag_lost(|slot| self.held_in(slot));
        if let Some(page) = lost.and_then(|handle| self.held(handle)) {
            page.drag_leave(&Dropped::default(), told);
        }
    }

    fn give_drop(&self, phase: &str, at: [f64; 2], Dropped { kinds, paths, text, .. }: &Dropped, told: &mut Vec<Self>) -> bool {
        let [x, y] = point(at);
        let field = *kinds == TEXT && phase != "leave" && self.ask(&[Input::Text("textDrop"), x, y]).is_some_and(|reply| reply.first() == Some(&1));
        let over_field = field && phase == "over";
        let phase = if over_field { "leave" } else { phase };
        if field && phase == "land" && self.touch(at, 0, &[Input::Int(typing::PASTE), Input::Text(text), x, y]) {
            if let Some(window) = running() {
                window.hand_to(self);
            }
            return true;
        }
        let board = if paths.is_empty() && *kinds != 0 { drops::board() } else { "" };
        let paths = paths.iter().map(|path| Input::Text(path)).collect::<Vec<_>>();
        let command = [Input::Text("drop"), Input::Text(phase), x, y, Input::Int(*kinds), Input::List(&paths), Input::Text(text), Input::Text(board)];
        let reply = loom_bridge::command_page(self.0.id, &command);
        self.collect();
        told.push(self.clone());
        over_field || reply.is_some_and(|reply| reply.last() == Some(&1))
    }

    pub(super) fn release_key(&self, name: Input<'_>) {
        let Some(released) = self.ask(&[Input::Text("gameKey"), name]) else { return };
        let mut released = Reader(&released);
        released.flag();
        while let Some(handler) = released.text() {
            let count = released.count().unwrap_or_default();
            let arguments = (0..count).map_while(|_| released.key_argument()).collect::<Vec<_>>();
            let arguments = arguments.iter().map(|name| name.as_deref().map_or(Input::Bool(false), Input::Text));
            self.handle(&handler, &arguments.collect::<Vec<_>>());
        }
    }
}

fn path(path: &str) {
    if let Some(page) = running() {
        let mut dropped = page.0.hands.dropped.borrow_mut();
        dropped.kinds |= FILES;
        dropped.paths.push(path.to_owned());
    }
}

fn carry(text: Option<&str>, picture: Option<(&str, &[u8])>) {
    if let Some(page) = running() {
        let kinds = if text.is_some() { TEXT } else { 0 } | if picture.is_some() { IMAGE } else { 0 };
        let picture = picture.map(|(kind, bytes)| (kind.to_owned(), bytes.to_vec()));
        page.0.hands.dropped.replace(Dropped { kinds, paths: Vec::new(), text: text.unwrap_or_default().to_owned(), picture });
    }
}

extern "C" fn change(kind: u32, x: f32, y: f32) {
    if let Some(page) = running() {
        page.drag(kind, [x.into(), y.into()]);
    }
}

fn released(name: &str, physical: u32) {
    if let Some(page) = running() {
        page.hear(Typed::Up { name: name.to_owned(), physical });
    }
}

pub(super) fn listen() {
    drops::drop_with(path, change, carry);
    held_keys::release_with(Some(released));
}

pub(super) fn forget() {
    drops::drop_no_more();
    held_keys::release_with(None);
}
