use super::{Input, Page, PictureSource, View, commands, set_own, super::{spelling, window}, running};
use std::{
    cell::Cell,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct System {
    pub is_dark: bool,
    pub reduces_motion: bool,
    pub reduces_transparency: bool,
}

static HAS_CHANGED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static SPELLER: Cell<u64> = const { Cell::new(0) };
    static WORDS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod desk {
    use super::{super::super::appearance::{self, LoomAppearance}, System, changed};

    extern "C" fn told(_: LoomAppearance, _: bool, _: bool) {
        changed();
    }

    #[cfg(target_os = "linux")]
    extern "C" fn ignored(_: super::super::super::portal::LoomPortalEvent) {}

    pub fn follow() {
        #[cfg(target_os = "linux")]
        super::super::super::portal::loom_portal_connect(ignored);
        appearance::loom_appearance_observe(told);
    }

    pub fn state() -> System {
        let LoomAppearance { dark, reduced_motion, reduced_transparency, .. } = appearance::current();
        System { is_dark: dark, reduces_motion: reduced_motion, reduces_transparency: reduced_transparency }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod desk {
    pub fn follow() {}

    pub fn state() -> super::System {
        super::System::default()
    }
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn changed() {
    HAS_CHANGED.store(true, Relaxed);
    window::loom_host_signal();
}

pub fn system() -> System {
    desk::follow();
    desk::state()
}

extern "C" fn attend() {
    let Some(page) = running() else { return };
    if HAS_CHANGED.swap(false, Relaxed) {
        page.follow_system(desk::state());
    }
}

pub(super) fn open_speller() {
    SPELLER.set(spelling::window_speller());
}

#[cfg(test)]
pub(super) fn give_speller(speller: u64) {
    SPELLER.set(speller);
}

#[cfg(test)]
pub(super) fn heard_words() -> usize {
    WORDS.get()
}

pub(super) fn misspelled(page: u64, waits: bool, offset: usize) -> Option<loom_bridge::Misspelled> {
    let speller = SPELLER.get();
    if speller == 0 {
        return None;
    }
    loom_bridge::misspelled_word(page, speller, WORDS.get(), waits, offset)
}

pub(super) fn accept(word: &str, keeps: bool) {
    let letters: Vec<_> = word.encode_utf16().collect();
    if let Some(revision) = loom_bridge::accept_word(SPELLER.get(), &letters, keeps) {
        WORDS.set(revision);
    }
}

pub(super) fn listen() {
    window::loom_host_attend(attend);
}

pub(super) fn forget() {
    let speller = SPELLER.take();
    if speller != 0 {
        loom_bridge::loom_bridge_free(speller);
    }
}

impl Page {
    pub(super) fn follow_system(&self, system: System) {
        let System { is_dark, reduces_motion, reduces_transparency } = system;
        let earlier = self.0.system.replace(system);
        let view = self.0.view.get();
        if view.reduces_motion != reduces_motion || earlier.reduces_transparency != reduces_transparency {
            self.0.view.set(View { reduces_motion, ..view });
            if view.reduces_motion != reduces_motion {
                if let Some(at) = self.0.slots.iter().position(|name| name == "env.reduceMotion") {
                    self.send(&[Input::Int(commands::SET), Input::Int(at as i64), Input::Bool(reduces_motion)]);
                }
                for (&slot, &generation) in self.0.motion_sources.borrow().iter() {
                    self.send(&[Input::Int(commands::SOURCE), Input::Int(slot.into()), Input::Int(generation as i64), Input::Bool(reduces_motion)]);
                }
            }
            if earlier.reduces_transparency != reduces_transparency {
                self.set("env.reduceTransparency", Input::Bool(reduces_transparency));
            }
            self.changed();
        }
        if earlier.is_dark != is_dark
            && let Ok(mut program) = self.0.program.try_borrow_mut()
        {
            self.0.is_told.set(true);
            program.darkened(self, is_dark);
            self.0.is_told.set(false);
        }
        self.tell();
    }

    pub fn wear(&self, is_dark: bool, palette: &[(String, [f64; 4])], pictures: PictureSource) {
        set_own(Some(pictures));
        let colors = palette.iter().map(|(name, color)| (&**name, color.map(Input::Double))).collect::<Vec<_>>();
        let colors = colors.iter().map(|(name, color)| (*name, Input::List(color))).collect::<Vec<_>>();
        let levels = self.levels();
        for page in levels.iter().map(|(page, _)| page).chain([self]) {
            page.0.view.set(View { is_dark, ..page.0.view.get() });
            page.command(&[Input::Text("theme"), Input::Record(&colors), Input::Null]);
        }
        for (page, _) in &levels {
            page.set("dark", Input::Bool(is_dark));
        }
        self.changed();
    }

    pub(super) fn check_spelling(&self) {
        self.follow_correction();
        let speller = SPELLER.get();
        if speller == 0 {
            return;
        }
        let waits = self.0.view.get().is_capturing;
        for page in self.tree() {
            let Some(found) = loom_bridge::spell_page(page.0.id, speller, WORDS.get(), waits) else { continue };
            WORDS.set(found.revision);
            if found.is_changed {
                page.0.is_changed.set(true);
            }
            if found.is_pending {
                window::loom_host_wake(1. / 60.);
            }
        }
    }
}
