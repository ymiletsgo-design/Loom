use crate::{
    access::{self, AccessHost, AccessNode},
    binary::DecodeProfile,
    controls::{
        Point,
        field_drag::FieldRoom,
        field_style::FieldHost,
        actions::{Actions, Tap},
        batch::{CapturedInstances, Change, Controls, Pinch, TimedInput},
        drops::{DropContents, DropShield, DropTargets, accepts, lands},
        edit_menu::{Correction, EditMenu, EditMenus, EditOffer, ShownEditMenu},
        hover::{CursorName, cursor_kind},
        page::ControlPage,
    },
    display::{Display, Exits, FoundMark, Grid, Sign},
    document::decode,
    identity::InstanceId,
    layout::{
        box_model::Size,
        flights::{Moment, Turn},
        page::{PageLayout, ShownText, TextHost},
        tree::Kind,
    },
    model::{Frame, SlotId, Trust},
    session::{Event, HostRows, Input, OpenError, Session},
    values::{Error, Result},
};
use std::hash::{Hash, Hasher};
use std::panic::{AssertUnwindSafe, catch_unwind};

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub enum ContextMenu {
    None,
    Fallback,
    Hit(crate::controls::hit::Hit),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Surface {
    pub viewport: Size,
    pub now: f64,
    pub reduces_motion: bool,
    pub reduces_transparency: bool,
    pub inactive: bool,
    pub fields: FieldHost,
    pub grid: Grid,
    pub dark: bool,
    pub right_to_left: bool,
    pub row_keep: Option<f64>,
    pub resources: u64,
    pub accessibility: bool,
}

impl Surface {
    fn validate(self) -> Result<()> {
        let density = self.grid.factor * self.grid.backing;
        if !self.now.is_finite()
            || self.row_keep.is_some_and(|n| !n.is_finite() || n < 0.)
            || !self.fields.text_field_inset.is_finite()
            || ![self.viewport.width, self.viewport.height]
                .into_iter()
                .all(|n| (0.0..=1e7).contains(&n))
            || ![self.grid.factor, self.grid.backing, density]
                .into_iter()
                .all(|n| n.is_finite() && n > 0.0 && (n * 1e7).is_finite() && n.recip().is_finite())
        {
            return Err(Error::InvalidReference);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    pub instance: u32,
    pub distance: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AccessAction {
    Press,
    Increment,
    Decrement,
    Named(u32),
    Swipe(u32),
    Link(u32),
    Segment(u32),
    ScrollTo(f64),
    StepField(u32, bool),
    SetField(u32, f64),
    Token(u32),
    Reveal(Option<u32>),
    Chart(u32),
    MoveBack,
    MoveForward,
}

pub struct Snapshot<'s, 'doc> {
    pub session_id: u64,
    pub seconds: f64,
    pub moves_on: bool,
    pub pager_turns: &'s [Turn],
    pub resources: u64,
    pub revision: u64,
    pub session: &'s Session<'doc>,
    pub layout: &'s PageLayout,
    pub display: &'s Display,
    pub access: &'s [AccessNode],
    pub viewport: Size,
    pub tooltip: Option<crate::controls::tooltip::ShownTooltip<'s>>,
    pub edit_menus: [Option<ShownEditMenu<'s>>; 2],
}

impl Snapshot<'_, '_> {
    pub fn spoken_field(&self, row: u32) -> Result<Option<access::SpokenField<'_>>> {
        match self.access.get(row as usize) {
            Some(node) => access::spoken_field(self.session, self.layout, node),
            None => Ok(None),
        }
    }

    pub fn has_tab_bar(&self) -> bool {
        self.layout.tabs.element().is_some()
    }
}

struct ToldView<'a> {
    view: &'a ControlPage,
    area: crate::model::Frame,
}

impl access::ToldPlaces for ToldView<'_> {
    fn frame(&self, instance: u32, part: Option<crate::model::Frame>) -> Option<(crate::model::Frame, Option<crate::model::Frame>)> {
        self.view.told_frame(instance, part, self.area)
    }

    fn is_interactive(&self, instance: u32) -> bool {
        self.view.answers(instance)
    }
}

#[derive(Default)]
struct Interaction {
    controls: Controls,
    actions: Actions,
    view: ControlPage,
    drops: DropTargets,
    edit_menus: EditMenus,
    text_action_hover: crate::controls::text_actions::TextActionHover,
    revision: u64,
    rich_text: Option<(u64, u32, bool)>,
    resting: crate::controls::tooltip::RestingPointer,
    typing: Option<crate::controls::typing::Typing>,
    entry: Option<crate::identity::InstanceId>,
    entry_clicks: i64,
}

fn typing_lines(session: &Session<'_>, props: &[crate::session::EvaluatedProperty]) -> Option<i64> {
    use crate::controls::field_label::{LINE_LIMIT, SECURE};
    let values = session.values();
    if props.iter().any(|p| p.key == SECURE && p.action.is_none() && values.truth(p.value).unwrap_or(true)) {
        return None;
    }
    let limit = props.iter().find(|p| p.key == LINE_LIMIT && p.action.is_none());
    Some(limit.and_then(|p| values.integer(p.value)).unwrap_or(1))
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        if self.session.has_lazy_rows() {
            self.session.release_row_buffers();
            self.layout.release_row_buffers();
        }
    }
}

pub struct Page<'doc> {
    interaction: Option<Box<Interaction>>,
    pager_turns: Vec<Turn>,
    follows_pointer: bool,
    slides: crate::layout::slides::Slides,
    session: Box<Session<'doc>>,
    layout: Box<PageLayout>,
    display: Box<Display>,
    access: Vec<AccessNode>,
    speech: access::PageSpeech,
    surface: Surface,
    session_id: u64,
    resources: u64,
    revision: u64,
    failed: bool,
    retries: bool,
    host_changed: bool,
    host_animation_ms: u32,
    host_timers: bool,
    looks_ahead: bool,
    media: Option<MediaTime>,
}

#[derive(Clone, Copy, Default)]
struct MediaTime {
    asked: Option<f64>,
    offset: f64,
}

impl MediaTime {
    const PAUSE: f64 = 1.0;

    fn follow(&mut self, now: f64, host: &mut impl TextHost) {
        if self.asked.is_some_and(|asked| (0.0..Self::PAUSE).contains(&(now - asked))) {
            return;
        }
        let is_first = self.asked.replace(now).is_none();
        let Some(offset) = host.media_time().map(|time| time - now).filter(|offset| offset.is_finite()) else { return };
        if is_first || offset < self.offset || offset > self.offset + Self::PAUSE {
            self.offset = offset;
        }
    }
}

#[derive(Default)]
struct OpenConfig {
    deferred: bool,
    scene_only: bool,
    exits: Exits,
    native_loops: bool,
    host_insets: Option<[f64; 2]>,
    host_rows: Vec<HostRows>,
    wallpaper: Option<(crate::display::HostWallpaper, i64)>,
    draws_pins: bool,
    host_animates: bool,
}

fn settle_switches(choices: &mut Vec<crate::controls::widgets::ToggleChoice>, session: &Session<'_>) {
    if choices.is_empty() {
        return;
    }
    choices.retain_mut(|choice| {
        let Some(instance) = session.instances().iter().find(|instance| instance.identity == choice.id) else {
            return false;
        };
        let Some(properties) = instance.properties.slice(session.properties()) else {
            return false;
        };
        let mut stamp = std::hash::DefaultHasher::new();
        for property in properties {
            property.key.hash(&mut stamp);
            match session.values().text(property.value) {
                Ok(text) => text.hash(&mut stamp),
                Err(_) => format!("{:?}", property.value).hash(&mut stamp),
            }
        }
        let value = crate::controls::tracking::current(session, properties) != 0.;
        choice.outlives_render(stamp.finish() as u32, value)
    });
}

fn show_switches(controls: &Controls, session: &Session<'_>, scene: &mut crate::display::Scene) -> bool {
    let identity = |at: u32| session.instances().get(at as usize).map(|instance| instance.identity);
    let held = controls.held_switch().and_then(|(at, preview)| Some((identity(at)?, preview)));
    let chosen = controls.switch_choices.iter().map(|choice| (choice.id, choice.side));
    scene.switches(held, chosen)
}

impl<'doc> Page<'doc> {
    pub fn open_bytes(
        bytes: &'doc [u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        catch_unwind(AssertUnwindSafe(|| {
            let session = if trust == Trust::App {
                let document = decode(bytes, DecodeProfile::Bundled).map_err(OpenError::Decode)?;
                Session::open_with_host(document, trust, initial, bindings)
                    .map_err(OpenError::Runtime)?
            } else {
                Session::open_restricted(bytes, trust, initial, bindings)?
            };
            Self::open(session, surface, host).map_err(OpenError::Runtime)
        }))
        .unwrap_or(Err(OpenError::Runtime(Error::PageFault)))
    }

    pub fn open_owned(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::open_owned_with_environment(
            bytes,
            trust,
            initial,
            bindings,
            Default::default(),
            surface,
            host,
        )
    }

    pub fn open_owned_with_environment(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::open_owned_configured(
            bytes,
            trust,
            initial,
            None,
            bindings,
            environment,
            surface,
            OpenConfig::default(),
            host,
        )
    }

    pub fn open_scene_only_with_environment(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::open_owned_configured(
            bytes,
            trust,
            initial,
            None,
            bindings,
            environment,
            surface,
            OpenConfig {
                scene_only: true,
                ..OpenConfig::default()
            },
            host,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_hosted_with_environment(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host_insets: Option<[f64; 2]>,
        wallpaper: (crate::display::HostWallpaper, i64),
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::open_hosted_with_chunks(
            bytes,
            trust,
            initial,
            None,
            bindings,
            environment,
            surface,
            host_insets,
            Vec::new(),
            wallpaper,
            host,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_hosted_with_chunks(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<crate::session::StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host_insets: Option<[f64; 2]>,
        host_rows: Vec<HostRows>,
        wallpaper: (crate::display::HostWallpaper, i64),
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::prepare_hosted(
            bytes, trust, initial, streamed, bindings, environment, surface, host_insets, host_rows, wallpaper,
            false, false, false, host,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_hosted(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<crate::session::StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host_insets: Option<[f64; 2]>,
        host_rows: Vec<HostRows>,
        wallpaper: (crate::display::HostWallpaper, i64),
        deferred: bool,
        draws_pins: bool,
        host_animates: bool,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        Self::open_owned_configured(
            bytes,
            trust,
            initial,
            streamed,
            bindings,
            environment,
            surface,
            OpenConfig {
                scene_only: true,
                exits: Exits::Hosted,
                native_loops: cfg!(target_vendor = "apple"),
                deferred,
                host_insets,
                host_rows,
                wallpaper: Some(wallpaper),
                draws_pins,
                host_animates,
            },
            host,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn open_owned_configured(
        bytes: &[u8],
        trust: Trust,
        initial: &[(SlotId, Input<'_>)],
        streamed: Option<crate::session::StreamedSlots<'_>>,
        bindings: &[crate::host::NamedBinding<'_, 'doc>],
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        config: OpenConfig,
        host: &mut (impl TextHost + AccessHost),
    ) -> std::result::Result<Self, OpenError> {
        use crate::document::{cached, shared};
        catch_unwind(AssertUnwindSafe(|| {
            let session = if trust == Trust::App {
                let document = cached(bytes, DecodeProfile::Bundled).map_err(OpenError::Decode)?;
                Session::create(
                    document,
                    trust,
                    initial,
                    streamed,
                    bindings,
                    !config.deferred,
                    Some(Box::new(environment)),
                )
                .map_err(OpenError::Runtime)?
            } else {
                let document = shared(bytes, DecodeProfile::Standard).map_err(OpenError::Decode)?;
                Session::start_restricted_with_chunks(
                    document,
                    trust,
                    initial,
                    streamed,
                    bindings,
                    environment,
                )?
            };
            Self::open_configured(Box::new(session), surface, config, host).map_err(OpenError::Runtime)
        }))
        .unwrap_or(Err(OpenError::Runtime(Error::PageFault)))
    }

    pub fn open(
        session: Session<'doc>,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<Self> {
        Self::open_configured(Box::new(session), surface, OpenConfig::default(), host)
    }

    #[inline(never)]
    fn open_configured(
        session: Box<Session<'doc>>,
        surface: Surface,
        config: OpenConfig,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<Self> {
        surface.validate()?;
        if config.host_insets.is_some_and(|all| all.iter().any(|n| !(0.0..=1e7).contains(n))) {
            return Err(Error::InvalidReference);
        }
        let mut display = Box::<Display>::default();
        display.scene_only = config.scene_only;
        let facts = session.document().facts();
        display.exits = config.exits;
        display.skip_field_labels = facts.skip_field_labels;
        let reads_media = facts.reads_media;
        let mut layout = Box::<PageLayout>::default();
        if session.has_lazy_rows() {
            layout.reuse_row_buffers();
        }
        layout.layout.holds_hidden_pages = matches!(config.exits, Exits::Hosted) && facts.holds_hidden_pages;
        layout.limits.draws_pins = config.draws_pins;
        layout.host_animates = config.host_animates;
        if config.native_loops {
            layout.set_native_loops(true);
        }
        if config.host_insets.is_some() {
            layout.set_host_insets(config.host_insets);
        }
        layout.set_host_rows(config.host_rows);
        if let Some((backdrop, phase)) = config.wallpaper {
            layout.set_wallpaper(backdrop, phase);
        }
        let mut page = Self {
            media: reads_media.then(MediaTime::default),
            interaction: None,
            pager_turns: Vec::new(),
            follows_pointer: false,
            slides: Default::default(),
            session,
            layout,
            display,
            access: Vec::new(),
            speech: access::PageSpeech::default(),
            surface,
            session_id: NEXT_ID
                .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                .map_err(|_| Error::Limit("session id"))?,
            resources: 0,
            revision: 0,
            failed: false,
            retries: false,
            host_changed: config.deferred,
            host_animation_ms: 0,
            host_timers: config.deferred,
            looks_ahead: false,
        };
        if config.deferred {
            if page.session.trust() != Trust::App { page.session.suspend_sources(); }
            return Ok(page);
        }
        catch_unwind(AssertUnwindSafe(|| page.present(surface, host, false)))
            .unwrap_or(Err(Error::PageFault))?;
        Ok(page)
    }

    pub fn with_session<T>(
        &mut self,
        run: impl FnOnce(&mut Session<'doc>) -> Result<T>,
    ) -> Result<T> {
        if self.failed {
            return Err(Error::PageFault);
        }
        let before = self.session.revision();
        let hovers = self.interaction.as_mut().filter(|state| state.controls.keeps_hover());
        let held = hovers.map(|state| (state.controls.capture(&mut self.session), state));
        let answer = catch_unwind(AssertUnwindSafe(|| run(&mut self.session)));
        if self.session.revision() != before {
            self.host_changed = true;
            self.host_animation_ms = self.host_animation_ms.max(self.session.animation_ms());
            if let Some((captured, state)) = held {
                state.controls.rebind(captured, &mut self.session);
            }
        }
        answer.unwrap_or_else(|_| {
            self.failed = true;
            Err(Error::PageFault)
        })
    }

    pub fn set_native_loops(&mut self) {
        self.layout.set_native_loops(true);
    }

    pub fn set_scene_only(&mut self, on: bool) {
        self.display.scene_only = on;
    }

    pub fn set_exits(&mut self, exits: Exits) {
        self.display.exits = exits;
        if exits == Exits::Skipped && let Some(scene) = self.display.drawing_mut() {
            scene.exits.clear();
        }
    }

    pub fn ensure_field_labels(&mut self) -> Result<()> {
        if self.display.skip_field_labels { Ok(()) } else { self.ensure_display() }
    }

    pub fn ensure_display(&mut self) -> Result<()> {
        if self.failed {
            return Err(Error::PageFault);
        }
        if !self.display.flat_dirty {
            return Ok(());
        }
        let changed = self
            .layout
            .ensure_flat_display(self.surface.viewport, self.surface.grid, &mut self.display);
        if changed && !self.display.skip_field_labels {
            self.display.append_field_labels(&self.layout, &self.session)?;
        }
        if !self.display.is_complete() {
            return Err(Error::Limit("display layers"));
        }
        Ok(())
    }

    pub fn set_host_insets(&mut self, insets: Option<[f64; 2]>) -> Result<()> {
        if insets.is_some_and(|all| all.iter().any(|n| !(0.0..=1e7).contains(n))) {
            return Err(Error::InvalidReference);
        }
        self.host_changed |= self.layout.set_host_insets(insets);
        Ok(())
    }

    pub fn set_host_rows(&mut self, rows: Vec<HostRows>) {
        self.host_changed |= self.layout.set_host_rows(rows);
    }

    pub fn swiped_rows(&self) -> Vec<crate::controls::reveal::RowState> {
        self.layout.row_states()
    }

    pub fn restore_swiped_rows(&mut self, rows: Vec<crate::controls::reveal::RowState>) {
        self.layout.restore_rows(rows);
        self.host_changed = true;
    }

    pub fn held_swipe(&self) -> Option<crate::controls::swipe::Held> {
        self.interaction.as_ref()?.controls.held_swipe()
    }

    pub fn follow_row_moves(&mut self, fades: bool, backdrop: Option<&str>) {
        if self.layout.follow_row_moves(fades, backdrop) && self.display.drawing().is_some() {
            self.layout.redraw();
            self.host_changed = true;
        }
    }

    pub fn set_looks_ahead(&mut self, on: bool) {
        self.looks_ahead = on;
    }

    pub fn set_wallpaper(&mut self, wallpaper: crate::display::HostWallpaper, phase: i64) {
        self.layout.set_wallpaper(wallpaper, phase);
    }

    pub fn set_timer_wall(&mut self, wall: Option<f64>) {
        self.display.set_timer_wall(wall);
    }

    pub fn hold_row(&mut self, instance: Option<u32>, key: Option<crate::session::Input<'_>>, offset: f64, once: bool) -> Result<()> {
        self.host_changed |= self.layout.hold_row(&self.session, instance, key, offset, once)?;
        Ok(())
    }

    pub fn host_load_more(&mut self) -> Result<Vec<String>> {
        self.layout.track_more_requests(&self.session)?;
        Ok(self.layout.take_more_requests())
    }

    pub fn request_scroll(&mut self, request: crate::layout::request::ScrollRequest) {
        self.layout.scroll_to(request);
    }

    pub fn request_scroll_after(&mut self, request: crate::layout::request::ScrollRequest, previous: Option<&str>) {
        self.layout.scroll_after(request, previous);
    }

    pub fn point_out(&mut self, name: &str, sign: Sign) -> Result<()> {
        if self.failed {
            return Err(Error::PageFault);
        }
        if let Sign::Pulse { start } | Sign::Light { start } = sign
            && !start.is_finite()
        {
            return Err(Error::InvalidReference);
        }
        self.layout.signs.ask(name, sign);
        Ok(())
    }

    pub fn scroll_moved_by(&mut self, request: &crate::layout::request::ScrollRequest) -> Option<(u32, f64)> {
        if self.failed {
            return None;
        }
        self.layout.scroll_moved_by(&mut self.session, request).ok()?
    }

    pub fn slide_motion(&mut self, instance: u32) -> Option<(f64, f64, f64, loom_motion::Curve)> {
        let element = self.layout.element(instance as usize)?;
        self.slides.motion(&mut self.layout, element)
    }

    pub fn slide_targets(&mut self) -> Vec<(u32, f64)> {
        self.slides.targets(&mut self.layout)
    }

    pub fn motion_schedule(&self) -> (bool, f64) {
        let wake = self.display.drawing().and_then(|s| s.wake);
        let immediate = self.layout.charts.waits()
            || self.layout.content_moving()
            || self.slides.moving()
            || self.layout.is_moving()
            || self.layout.awaits_rows()
            || wake.is_none() && self.layout.has_entrances()
            || self.layout.asks_for_more()
            || self.layout.answers.is_due
            || self.layout.signs.is_due()
            || self.layout.row_drag.as_ref().is_some_and(|drag| drag.moves(self.surface.now))
            || self
                .interaction
                .as_ref()
                .is_some_and(|i| i.controls.steps_move(self.surface.now) || i.edit_menus.moves())
            || self.session.scene_moving()
            || self.display.drawing().is_some_and(|s| s.host_physics_moving())
            || wake.is_some_and(|delay| delay <= 0.0);
        let due = [
            if self.host_timers { None } else { self.session.next_deadline() },
            self.display.drawing().and_then(|s| s.next(self.surface.now)),
            self.tips().and_then(|tips| tips.next_due()),
            self.layout.row_drag.as_ref().and_then(|drag| drag.due()),
            self.interaction.as_ref().and_then(|i| i.typing.as_ref()?.drag.scrolls_at()),
        ]
        .into_iter()
        .flatten()
        .fold(f64::INFINITY, f64::min);
        (immediate, due)
    }

    pub fn spoken_frame(
        &mut self,
        instance: u32,
        identity: crate::identity::InstanceId,
        slide: (u32, f64),
        viewport: crate::model::Frame,
        clipped: bool,
    ) -> Result<Option<crate::model::Frame>> {
        self.sync_controls()?;
        Ok(self.interaction.as_ref().and_then(|state| {
            state.view.spoken_frame(instance, identity, slide, viewport, clipped)
        }))
    }

    pub fn spoken_chart_step(&mut self, instance: u32, index: usize) -> Result<Option<access::SpokenChartChange>> {
        if !access::can_adjust(&self.session, instance)? {
            return Ok(None);
        }
        self.layout.spoken_chart_step(&self.session, instance, index)
    }

    pub fn spoken_nodes(&mut self, host: &impl AccessHost) -> Result<Vec<AccessNode>> {
        self.access_rows(host, false)
    }

    pub fn told(&mut self, host: &impl AccessHost, area: crate::model::Frame) -> Result<Option<Vec<access::Told>>> {
        self.sync_controls()?;
        let nodes = self.access_rows(host, true)?;
        let Some(state) = &self.interaction else { return Ok(None) };
        let places = ToldView { view: &state.view, area };
        access::Teller { session: &self.session, layout: &self.layout, scene: self.display.drawing(), places, host }.tell(&nodes)
    }

    pub fn follow_told(&mut self, identity: u64, part: Option<u32>, name: Option<u32>, host: &mut (impl TextHost + AccessHost)) -> Result<bool> {
        self.sync_controls()?;
        let nodes = self.access_rows(host, true)?;
        let is_told = |node: &AccessNode| self.session.instances()[node.instance as usize].identity.0 == identity;
        let Some(row) = nodes.iter().position(is_told) else { return Ok(false) };
        let action = match (part, name) {
            (Some(part), _) if self.layout.has_segment(nodes[row].element, part as usize) => AccessAction::Reveal(Some(part)),
            (None, Some(name)) => {
                let offered = access::offered_actions(&self.session, &self.layout, nodes[row].instance)?.into_iter().nth(name as usize);
                match offered.map(|offered| offered.action) {
                    Some(action @ (AccessAction::Chart(_) | AccessAction::MoveBack | AccessAction::MoveForward)) => action,
                    _ => return Ok(false),
                }
            }
            _ => return Ok(false),
        };
        let kept = std::mem::replace(&mut self.access, nodes);
        let follows = self.accessibility_action(self.revision, row as u32, action, Tap::default(), host);
        if !matches!(follows, Ok(true)) {
            self.access = kept;
        }
        follows
    }

    fn access_rows(&mut self, host: &impl AccessHost, drawn_controls: bool) -> Result<Vec<AccessNode>> {
        let focus = self.interaction.as_ref().and_then(|state| state.controls.focus);
        let mut nodes = self.layout.access_rows(&self.session, host, focus, drawn_controls)?;
        self.layout.mark_focus(&mut nodes, focus, host.spoken());
        Ok(nodes)
    }

    pub fn snapshot(&self) -> Result<Snapshot<'_, 'doc>> {
        if self.failed {
            return Err(Error::PageFault);
        }
        Ok(Snapshot {
            session_id: self.session_id,
            seconds: self.surface.now,
            moves_on: self.layout.charts.waits() || self.layout.content_moving() || self.slides.moving() || self.layout.is_moving() || self.layout.awaits_rows() || self.layout.has_entrances() || self.layout.asks_for_more() || self.layout.answers.is_due || self.layout.signs.is_due() || self.interaction.as_ref().is_some_and(|i| i.controls.steps_move(self.surface.now) || i.edit_menus.moves()) || self.display.drawing().is_some_and(|s| s.wake.is_some()),
            pager_turns: &self.pager_turns,
            resources: self.resources,
            revision: self.revision,
            session: &self.session,
            layout: &self.layout,
            display: &self.display,
            access: &self.access,
            viewport: self.surface.viewport,
            tooltip: self.tooltip(),
            edit_menus: self.interaction.as_ref().map_or_else(Default::default, |state| state.edit_menus.shown()),
        })
    }

    pub fn step(
        &mut self,
        events: &[Event<'_>],
        scrolls: &[Scroll],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<Snapshot<'_, 'doc>> {
        self.step_events(events, scrolls, surface, host)?;
        self.look_again(surface, host)?;
        self.snapshot()
    }

    fn step_events(
        &mut self,
        events: &[Event<'_>],
        scrolls: &[Scroll],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        if self.failed {
            if !std::mem::take(&mut self.retries) {
                return Err(Error::PageFault);
            }
            self.failed = false;
            self.host_changed = true;
        }
        match catch_unwind(AssertUnwindSafe(|| {
            self.advance(events, scrolls, surface, host)
        })) {
            Ok(result) => {
                if self.failed {
                    self.settle(&result);
                }
                result?;
            }
            Err(_) => {
                self.failed = true;
                return Err(Error::PageFault);
            }
        }
        if self.layout.charts.waits() || self.interaction.as_ref().is_some_and(|i| i.controls.follows_frames()) {
            let report = TimedInput {
                time: surface.now,
                event: crate::controls::batch::Input::ReportSteps,
            };
            self.control(&[report], surface, host, |_, _, _| Tap::default())?;
        }
        self.time_row(surface, host)
    }

    pub fn refresh_environment(
        &mut self,
        environment: crate::environment::Environment<'doc>,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<Snapshot<'_, 'doc>> {
        self.reconfigure(surface, host, |session| {
            session.refresh_environment(environment)
        })
    }

    pub fn suspend_sources(&mut self) -> Vec<(SlotId, u64)> {
        self.session.suspend_sources()
    }

    pub fn activate_sources(
        &mut self,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<Snapshot<'_, 'doc>> {
        self.reconfigure(surface, host, Session::activate_sources)
    }

    fn reconfigure(
        &mut self,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        update: impl FnOnce(&mut Session<'doc>) -> Result<()>,
    ) -> Result<Snapshot<'_, 'doc>> {
        if self.failed {
            return Err(Error::PageFault);
        }
        surface.validate()?;
        match catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            let captured = self
                .interaction
                .as_ref()
                .map(|state| state.controls.capture(&mut self.session));
            update(&mut self.session)?;
            self.pager_turns.clear();
            self.present_with_field(surface, host, true, None, captured)?;
            Ok(())
        })) {
            Ok(result) => result?,
            Err(_) => {
                self.failed = true;
                return Err(Error::PageFault);
            }
        }
        self.leave_unseen_focus(host)?;
        self.snapshot()
    }

    pub fn accessibility_action(
        &mut self,
        revision: u64,
        row: u32,
        action: AccessAction,
        tap: Tap,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        if self.failed {
            return Err(Error::PageFault);
        }
        let Some(node) = self.access.get(row as usize) else {
            return Ok(false);
        };
        let on_control = matches!(
            action,
            AccessAction::Press | AccessAction::Increment | AccessAction::Decrement | AccessAction::ScrollTo(_) | AccessAction::Link(_) | AccessAction::Segment(_)
                | AccessAction::StepField(..) | AccessAction::SetField(..) | AccessAction::Token(_)
        );
        if revision != self.revision || on_control && !node.enabled {
            return Ok(false);
        }
        let instance = node.instance;
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let AccessAction::Reveal(part) = action {
                return self.reveal(row, part, host);
            }
            let node = &self.access[row as usize];
            let link = match action {
                AccessAction::Press => node.link.clone(),
                AccessAction::Link(index) => {
                    let links = access::text_links(&self.session, &self.layout, node)?;
                    let Some(link) = links.into_iter().nth(index as usize) else { return Ok(false) };
                    Some(link.target)
                }
                AccessAction::Segment(index) if !self.layout.has_segment(node.element, index as usize) => return Ok(false),
                _ => None,
            };
            let state = self.interaction.get_or_insert_with(Box::default);
            if state.revision != self.revision {
                state.view.sync(&self.session, &mut self.layout)?;
                state.revision = self.revision;
            }
            let scene = state.view.scene().ok_or(Error::InvalidReference)?;
            let target = scene
                .targets
                .get(instance as usize)
                .ok_or(Error::InvalidReference)?;
            if on_control && target.control.disabled || target.control.busy {
                return Ok(false);
            }
            let pressed = Change::Activate { instance, local: Some(tap.local) };
            let mut change = None;
            if let AccessAction::Token(index) = action {
                let keys = if node.role == access::Role::Tokens { crate::controls::token_input::token_keys(&self.session, instance)? } else { Vec::new() };
                let Some(&token) = keys.get(index as usize) else { return Ok(false) };
                if access::answers_press(&self.session, instance)? {
                    change = Some(pressed);
                } else {
                    self.layout.measure_tokens(&self.session, host)?;
                    self.layout.choose_token(&self.session, instance, Some(token), &mut Vec::new())?;
                    if state.controls.focus != Some(instance) {
                        state.controls.set_focus(Some(instance));
                        change = Some(Change::Focus(Some(instance)));
                    }
                }
            }
            if let AccessAction::Chart(index) = action {
                change = if access::can_adjust(&self.session, instance)? {
                    self.layout.chart_step(&self.session, instance, index as usize)?
                } else {
                    None
                };
                if change.is_none() {
                    return Ok(false);
                }
            }
            let captured = state.controls.capture(&mut self.session);
            let mut dispatch = |change| {
                state.actions.dispatch_accessibility(
                    &mut self.session,
                    scene.targets,
                    &mut state.controls,
                    change,
                    tap,
                )
            };
            let performed = match action {
                _ if node.role == access::Role::ScrollBar => Ok(target.scroll.is_some_and(|position| {
                    let turns = access::turn(&self.session, &mut self.layout, node.element, position, action);
                    if turns && !position.horizontal {
                        state.controls.bars.scrolled = Some((self.layout.identity(node.element), self.surface.now));
                    }
                    turns
                })),
                AccessAction::StepField(..) | AccessAction::SetField(..) if node.role == access::Role::TimePicker => {
                    access::change_time(&mut self.session, instance, action)
                }
                AccessAction::Token(_) | AccessAction::Chart(_) => change.map_or(Ok(true), |change| dispatch(change).map(|_| true)),
                _ if !node.has_actions() => Ok(false),
                _ if let Some(target) = link => state.actions.follow_link(&mut self.session, instance, target).map(|()| true),
                AccessAction::Press => dispatch(pressed),
                AccessAction::Increment => dispatch(Change::Adjust {
                    instance,
                    direction: 1,
                }),
                AccessAction::Decrement => dispatch(Change::Adjust {
                    instance,
                    direction: -1,
                }),
                AccessAction::Segment(index) => dispatch(Change::Pick {
                    instance,
                    index: index as usize,
                }),
                AccessAction::Link(_) | AccessAction::ScrollTo(_) | AccessAction::StepField(..) | AccessAction::SetField(..) | AccessAction::Reveal(_) => Ok(false),
                AccessAction::Named(_)
                | AccessAction::Swipe(_)
                | AccessAction::MoveBack
                | AccessAction::MoveForward => access::perform(&mut self.session, &mut self.layout, instance, action),
            }?;
            if !performed {
                return Ok(false);
            }
            if self.display.show_thumbs(state.controls.thumbs(self.surface.now)) {
                self.layout.redraw();
            }
            self.pager_turns.clear();
            let is_token_action = matches!(action, AccessAction::Token(_));
            self.present_with_field(self.surface, host, false, None, Some(captured))?;
            if is_token_action {
                self.sync_token_editor();
            }
            Ok(true)
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        if matches!(result, Ok(true)) {
            self.leave_unseen_focus(host)?;
        }
        result
    }

    fn reveal(&mut self, row: u32, part: Option<u32>, host: &mut (impl TextHost + AccessHost)) -> Result<bool> {
        self.sync_controls()?;
        let node = &self.access[row as usize];
        let (role, instance) = (node.role, node.instance);
        let identity = self.session.instances()[instance as usize].identity;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        if state.view.targets().get(instance as usize).is_none_or(|target| target.control.busy) {
            return Ok(false);
        }
        let index = part.map(|part| part as usize);
        let frame = match (role, index) {
            (access::Role::Tokens, None) => return Ok(false),
            (access::Role::Tokens, Some(index)) if index >= crate::controls::token_input::token_keys(&self.session, instance)?.len() => return Ok(false),
            (access::Role::CodeField, Some(index)) if index >= access::code_cells(&self.session, &self.layout, node)?.items.len() => return Ok(false),
            (access::Role::TimePicker, Some(index)) if index >= access::time_fields(&self.session, &self.layout, node)?.items.len() => return Ok(false),
            (access::Role::Tokens | access::Role::CodeField | access::Role::TimePicker, _) | (_, None) => None,
            (_, Some(index)) if self.layout.has_segment(node.element, index) => {
                let scene = self.display.drawing_mut();
                let offset = scene.map_or(0., |scene| scene.reveal_segment(&self.layout, node.element, index));
                self.layout.segment_layout(node.element).and_then(|layout| layout.slots(offset).nth(index))
            }
            (_, Some(index)) => {
                let Some(frame) = self.link_frames(row, host)?.into_iter().nth(index) else { return Ok(false) };
                frame
            }
        };
        if self.layout.has_tokens(&self.session, instance) {
            self.layout.measure_tokens(&self.session, host)?;
            self.layout.reveal_token(&self.session, instance, index);
        }
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let captured = state.controls.capture(&mut self.session);
        if self.layout.awaits_rows() {
            self.layout.open_rows(f64::INFINITY);
            self.session.project(|session| session.show(&mut self.layout, host, self.surface.viewport))?;
            state.view.sync(&self.session, &mut self.layout)?;
        }
        let instance = self.session.instances().iter().position(|node| node.identity == identity).ok_or(Error::InvalidReference)?;
        for (scroll, distance) in state.view.reveal_steps(instance as u32, frame) {
            let Some(e) = self.layout.element(scroll as usize) else { continue };
            self.layout.cancel_scroll(e);
            self.slides.stop(self.layout.identity(e));
            self.layout.follow_scroll(e, distance);
        }
        self.layout.redraw();
        self.pager_turns.clear();
        self.present_with_field(self.surface, host, false, None, Some(captured))?;
        Ok(true)
    }

    pub fn step_inputs(
        &mut self,
        events: &[Event<'_>],
        inputs: &[TimedInput<'_>],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        tap: impl FnMut(u32, Option<Point>, bool) -> Tap,
    ) -> Result<(Snapshot<'_, 'doc>, &[Change])> {
        if inputs.is_empty() {
            return self
                .step(events, &[], surface, host)
                .map(|snapshot| (snapshot, &[][..]));
        }
        if inputs.iter().any(|input| !input.time.is_finite())
            || inputs.windows(2).any(|pair| pair[0].time > pair[1].time)
        {
            return Err(Error::InvalidReference);
        }
        self.layout.answers.is_paused = true;
        let stepped = self
            .step_events(events, &[], surface, host)
            .and_then(|()| {
                if self.takes_rows(inputs) {
                    self.control_rows(inputs, surface, host, tap)
                } else {
                    self.control(inputs, surface, host, tap)
                }
            })
            .and_then(|()| {
                use crate::controls::batch::Input;
                let tap = self.interaction.as_mut().and_then(|s| s.controls.take_text_action());
                let hover = inputs.iter().any(|i| matches!(i.event, Input::Hover { .. } | Input::LeaveLook | Input::HoverAction { point: None, .. }));
                if tap.is_some() || hover && (host.pointer_action().is_some() || self.hovered_text_action().is_some()) {
                    Session::project_with(self, |page| &mut page.session, |page| {
                        if let Some(action) = tap {
                            page.perform_text_action(&action, "tap", host)?;
                        }
                        if hover {
                            page.update_text_action_hover(host.pointer_action().cloned(), host)?;
                        }
                        Ok(())
                    })?;
                }
                self.look_again(surface, host)
            });
        self.layout.answers.is_paused = false;
        stepped?;
        self.interaction.as_mut().ok_or(Error::PageFault)?.controls.ask_for_hover();
        let changes = self
            .interaction
            .as_ref()
            .ok_or(Error::PageFault)?
            .controls
            .changes();
        Ok((self.snapshot()?, changes))
    }

    pub fn text_point(&mut self, point: Point, instance: u32) -> Option<Point> {
        self.sync_controls().ok()?;
        let scene = self.interaction.as_mut()?.view.scene()?;
        crate::controls::hit::HitWalk::default().local_point(&scene.tree, scene.root, instance, point)
    }

    pub fn takes_click(&mut self, point: Point, paints_background: bool) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .is_some_and(|state| state.view.takes_click(point, paints_background)))
    }

    pub fn scroll_instance(&self, name: Option<&str>) -> Option<u32> {
        let root = self.layout.root();
        if self.failed || root == crate::layout::tree::NIL {
            return None;
        }
        let e = match name {
            None => self.layout.first_scroll(root)?,
            Some(name) => self.layout.find(&self.session, name).ok()??,
        };
        if self.layout.layout.tree.n(e).kind != crate::layout::tree::Kind::Scroll {
            return None;
        }
        self.layout.instance(e)
    }

    pub fn reveal_ready(&mut self, name: &str) -> bool {
        !self.failed && !name.is_empty() && (self.named_instance(name).is_some()
            || self.layout.matching_row(&mut self.session, name, None).ok().flatten().is_some())
    }

    pub fn named_instance(&self, name: &str) -> Option<u32> {
        let element = self.layout.find(&self.session, name).ok()??;
        self.layout.instance(element)
    }

    pub fn position_pins(&mut self, pins: std::collections::HashMap<crate::identity::InstanceId, f64>) -> Result<()> {
        if pins.len() > crate::values::COLLECTION_LIMIT || pins.values().any(|shift| !shift.is_finite()) { return Err(Error::InvalidReference) }
        self.sync_controls()?;
        if self.layout.limits.draws_pins && self.layout.place_pins(&pins) && self.display.drawing().is_some() {
            self.layout.redraw();
            self.host_changed = true;
        }
        self.interaction.as_mut().ok_or(Error::PageFault)?.view.position_pins(&self.session, &self.layout, pins)
    }

    pub fn slide_rows(&mut self, slides: impl IntoIterator<Item = (crate::identity::InstanceId, crate::display::RowSlide)>) {
        if self.layout.slide_rows(slides) {
            self.show_rows_again();
        }
    }

    pub fn watch_leaving_row(&mut self, id: crate::identity::InstanceId) {
        if self.layout.watch_leaving_row(id) {
            self.show_rows_again();
        }
    }

    pub fn fade_leaving_row(&mut self, id: crate::identity::InstanceId, place: [f64; 2], start: f64, seconds: f64) {
        self.layout.fade_leaving_row(id, place, start, seconds);
        self.show_rows_again();
    }

    pub fn drop_leaving_rows(&mut self, ids: Vec<crate::identity::InstanceId>) {
        self.layout.drop_leaving_rows(ids);
        self.show_rows_again();
    }

    fn show_rows_again(&mut self) {
        self.layout.redraw();
        self.host_changed = true;
    }

    pub fn original_pin_frame(&mut self, at: u32) -> Result<Frame> {
        self.sync_controls()?;
        self.interaction.as_ref().and_then(|state| state.view.original_pin_frame(&self.session, at)).ok_or(Error::InvalidReference)
    }

    pub fn control_frame(&mut self, instance: u32) -> Result<crate::model::Frame> {
        self.sync_controls()?;
        let state = self.interaction.as_ref().ok_or(Error::PageFault)?;
        state.view.translated_frame(instance).ok_or(Error::PageFault)
    }

    pub fn inspected_frame(&mut self, instance: u32) -> Result<Frame> {
        self.inspected_frame_in(instance, None)
    }

    pub fn inspected_frame_in(&mut self, instance: u32, container: Option<u32>) -> Result<Frame> {
        self.sync_controls()?;
        self.interaction.as_ref().and_then(|state| state.view.inspected_frame_in(instance, container)).ok_or(Error::PageFault)
    }

    pub fn context_hit(&mut self, point: Point, text_menu: bool) -> Result<Option<crate::controls::hit::Hit>> {
        Ok(match self.context_menu(point, text_menu)? {
            ContextMenu::Hit(hit) => Some(hit),
            ContextMenu::None | ContextMenu::Fallback => None,
        })
    }

    pub fn context_menu(&mut self, point: Point, text_menu: bool) -> Result<ContextMenu> {
        if text_menu && self.text_hit(point)?.is_some() {
            return Ok(ContextMenu::Fallback);
        }
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        Ok(match state.controls.menu_hit(&scene, point) {
            Some(hit) => ContextMenu::Hit(hit),
            None => ContextMenu::None,
        })
    }

    pub fn is_on_hidden_page(&mut self, instance: u32) -> bool {
        let mut held = instance;
        let mut next = self.session.instances().get(instance as usize).and_then(|item| item.parent);
        while let Some(at) = next {
            let (Some(owner), Some(page)) = (self.layout.element(at as usize), self.layout.element(held as usize)) else { return false };
            let tree = &mut self.layout.layout.tree;
            if tree.is_pager(owner) && !tree.page_attached(owner, page) {
                return true;
            }
            if !tree.n(owner).kind.transparent() {
                held = at;
            }
            next = self.session.instances().get(at as usize).and_then(|item| item.parent);
        }
        false
    }

    pub fn strip_slot(&self, id: crate::identity::InstanceId, x: f64) -> Option<usize> {
        self.display.drawing()?.strip_slot(id, x)
    }

    pub fn strip_slots(&self, id: crate::identity::InstanceId) -> Option<Vec<crate::model::Frame>> {
        self.display.drawing()?.strip_slots(id)
    }

    pub fn measure_root<H: TextHost>(&mut self, host: &mut H, proposal: Size) -> Result<Size> {
        self.layout.measure_root(&self.session, host, proposal)
    }

    pub fn check_press_target(&mut self, window: bool, topmost: bool) {
        if let Some(state) = &mut self.interaction {
            state.controls.check_press_target(window, topmost);
        }
    }

    pub fn checks_window(&self) -> bool {
        self.interaction.as_ref().is_some_and(|i| i.controls.window_press().is_some())
    }

    pub fn window_press_local(&mut self, point: Point) -> Result<Option<Point>> {
        self.sync_controls()?;
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = interaction.view.scene().ok_or(Error::PageFault)?;
        let Some(pressed) = interaction.controls.window_press() else { return Ok(None) };
        Ok(interaction.controls.hit(&scene, point, |id, _| id == pressed).map(|hit| hit.point))
    }

    pub fn holding_text(&self) -> bool {
        self.interaction.as_ref().is_some_and(|state| state.controls.presses_link())
    }

    pub fn hold_deadline(&self) -> Option<f64> {
        self.interaction.as_ref()?.controls.hold_deadline()
    }

    pub fn glass_press(&mut self, point: Point) -> Result<crate::controls::page::GlassPress> {
        self.press_targets(point).map(|(glass, _)| glass)
    }

    pub fn press_targets(&mut self, point: Point) -> Result<(crate::controls::page::GlassPress, Option<crate::controls::hit::Hit>)> {
        self.sync_controls()?;
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = interaction.view.scene().ok_or(Error::PageFault)?;
        scene.press_targets(&self.session, &self.layout, point)
    }

    pub fn needs_platform_pointer(&mut self, point: Point, press: bool) -> Result<bool> {
        Ok(self.pointer_route(point, press)? == crate::controls::page::PointerRoute::Platform)
    }

    pub fn pointer_route(&mut self, point: Point, press: bool) -> Result<crate::controls::page::PointerRoute> {
        self.pointer_route_with_reorder(point, press, true)
    }

    pub fn pointer_route_with_reorder(&mut self, point: Point, press: bool, platform_reorder: bool) -> Result<crate::controls::page::PointerRoute> {
        self.pointer_route_with_text(point, press, platform_reorder, true, true, |_, _| false)
    }

    pub fn pointer_route_with_covers(
        &mut self, point: Point, press: bool, platform_reorder: bool,
        mut covered: impl FnMut(&crate::layout::page::TextSpot, &Session<'_>) -> bool,
    ) -> Result<crate::controls::page::PointerRoute> {
        self.pointer_route_with_text(point, press, platform_reorder, false, true, move |spot, session| {
            !press || !covered(spot, session)
        })
    }

    pub fn pointer_route_with_platform(
        &mut self, point: Point, press: bool, platform_controls: bool, platform_ripples: bool,
        text_hit: impl FnMut(&crate::layout::page::TextSpot, &Session<'_>) -> bool,
    ) -> Result<crate::controls::page::PointerRoute> {
        self.pointer_route_with_text(point, press, platform_controls, false, platform_ripples, text_hit)
    }

    fn pointer_route_with_text(
        &mut self, point: Point, press: bool, platform_controls: bool, platform_text: bool,
        platform_ripples: bool,
        mut text_hit: impl FnMut(&crate::layout::page::TextSpot, &Session<'_>) -> bool,
    ) -> Result<crate::controls::page::PointerRoute> {
        self.sync_controls()?;
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = interaction.view.scene().ok_or(Error::PageFault)?;
        let (session, layout, revision, known) = (&self.session, &self.layout, self.revision, &mut interaction.rich_text);
        Ok(scene.pointer_route(session, point, press, platform_controls, platform_ripples, platform_text, |hit, selectable| {
            let instance = hit.instance;
            let interactive = selectable || match *known {
                Some((at, text, is_rich)) if (at, text) == (revision, instance) => is_rich,
                _ => {
                    let is_rich = access::answers_pointer(session, layout, instance).unwrap_or(true);
                    *known = Some((revision, instance, is_rich));
                    is_rich
                }
            };
            layout.text_spot(session, instance, hit.point).ok().flatten().is_some_and(|spot| {
                if platform_text {
                    !access::answers_pointer(session, layout, instance).unwrap_or(true)
                } else {
                    interactive && text_hit(&spot, session)
                }
            })
        }))
    }

    pub fn control_hit(&mut self, point: Point) -> Result<Option<crate::controls::hit::Hit>> {
        self.hit_where(None, point, |_, control| control.interactive() && !control.busy)
    }

    pub fn field_at(&mut self, wanted: u8, point: Point) -> Result<Option<u64>> {
        let hit = self.hit_where(None, point, |kind, control| kind == wanted && !control.busy)?;
        Ok(hit.map(|h| self.session.instances()[h.instance as usize].identity.0))
    }

    pub fn text_drop_at(&mut self, point: Point) -> Result<Option<crate::controls::hit::Hit>> {
        use crate::{controls::field_label::{SECRET_FIELD, SECURE}, layout::tree::Kind, model::Value};
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        let mut walk = crate::controls::hit::HitWalk::default();
        let found = walk.first(&scene.tree, scene.root, point, |hit| scene.targets[hit.instance as usize].takes_press());
        let Some(hit) = found else { return Ok(None) };
        let (node, values) = (self.session.instances()[hit.instance as usize], self.session.values());
        let target = &scene.targets[hit.instance as usize];
        let is_field = matches!(Kind::from_code(node.kind), Some(Kind::TextField | Kind::SearchField | Kind::TokenField));
        let is_open = !target.declines_focus || self.layout.active_field(hit.instance).is_some();
        if !is_field || !is_open || target.control.disabled {
            return Ok(None);
        }
        for property in node.properties.slice(self.session.properties()).unwrap_or_default() {
            let is_secret = match property.key {
                SECURE => values.truth(property.value)?,
                SECRET_FIELD => property.value != Value::Null && !values.text(property.value)?.is_empty(),
                _ => false,
            };
            if is_secret {
                return Ok(None);
            }
        }
        Ok(Some(hit))
    }

    pub fn segment_wheel_at(&mut self, point: Point, slide: Option<Scroll>) -> Result<Option<(u64, f64)>> {
        use crate::layout::tree::Kind;
        if !self.session.document().facts().has_segments {
            return Ok(None);
        }
        let Some(hit) = self.hit_where(slide, point, |kind, _| kind == Kind::Segments as u8)? else { return Ok(None) };
        let id = self.session.instances()[hit.instance as usize].identity;
        Ok(self.display.drawing().and_then(|scene| scene.strip_limit(id)).map(|limit| (id.0, limit)))
    }

    pub fn turn_segment_wheel(&mut self, id: u64, x: f64, y: f64, shift: bool) -> Option<bool> {
        if !x.is_finite() || !y.is_finite() { return None; }
        let changed = self.display.drawing_mut()?.turn_strip(crate::identity::InstanceId(id), x, y, shift)?;
        if changed { self.layout.redraw(); }
        Some(changed)
    }

    pub fn horizontal_swipe(&mut self, point: Point) -> Result<(u8, f64, f64)> {
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        if state.controls.hit(&scene, point, |_, t| {
            t.scroll.is_some_and(|s| s.horizontal && s.furthest > 0.) && !t.scroll_policy.pager
        }).is_some() {
            return Ok((1, 0., 0.));
        }
        if self.segment_wheel_at(point, None)?.is_some_and(|(_, limit)| limit > 0.) {
            return Ok((1, 0., 0.));
        }
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        if let Some(hit) = state.controls.hit(&scene, point, |_, t| t.reveal_edge.is_some()) {
            let width = scene.tree.nodes[hit.instance as usize].frame.width;
            return Ok((2, hit.point.x, width));
        }
        Ok((0, 0., 0.))
    }

    pub fn keep_page(&mut self, instance: u32, index: i32) -> Option<()> {
        let e = self.layout.element(instance as usize)?;
        let tree = &mut self.layout.layout.tree;
        if !tree.is_pager(e) || index < -1 || index >= 0 && index as usize >= tree.laid(e).len() {
            return None;
        }
        if std::mem::replace(&mut tree.own_scroll(e).pager_keep, index) != index {
            tree.invalidate(e);
            self.layout.invalidate_layout();
            self.layout.redraw();
            self.host_changed = true;
        }
        Some(())
    }

    pub fn pager_blocks_swipe_back(&mut self) -> Result<bool> {
        use crate::layout::style::flag;
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        let instances = self.session.instances();
        let mut hidden = vec![false; instances.len()];
        for (i, item) in instances.iter().enumerate() {
            let Some(e) = self.layout.element(i) else { continue };
            let is_hidden = item.parent.is_some_and(|p| hidden[p as usize])
                || !self.layout.layout.tree.is_live(e)
                || self.layout.layout.tree.style(e).has(flag::HIDDEN);
            hidden[i] = is_hidden;
            if !is_hidden
                && scene.targets.get(i).is_some_and(|t| t.scroll_policy.pager && !t.control.disabled)
                && self.layout.layout.tree.selected_page(e) > 0
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn swipe_target(&mut self, point: Point, row: bool, slide: Option<Scroll>) -> Result<Option<u32>> {
        let facts = self.session.document().facts();
        if row && !facts.has_reveal || !row && !facts.has_swipe {
            return Ok(None);
        }
        self.after_slide(slide, |controls, scene, _| controls.swipe_hit(scene, point, row, false).map(|hit| hit.instance))
    }

    pub fn wheel_handler(&mut self, point: Point, slide: Option<Scroll>) -> Result<Option<u32>> {
        if !self.session.document().facts().has_wheel_handler {
            return Ok(None);
        }
        self.after_slide(slide, |controls, scene, _| controls.wheel_handler(scene, point))
    }

    pub fn monitors_pinches(&mut self) -> Result<bool> {
        if !self.session.document().facts().has_pinch {
            return Ok(false);
        }
        self.after_slide(None, |controls, scene, _| controls.monitors_pinches(scene, true))
    }

    pub fn pinch_handler(&mut self, kind: Pinch, point: Point, slide: Option<Scroll>) -> Result<Option<u32>> {
        if !self.session.document().facts().has_pinch {
            return Ok(None);
        }
        self.after_slide(slide, |controls, scene, _| controls.pinch_handler(scene, kind, point))
    }

    pub fn wheel_blocked(&mut self, point: Point, paging: bool, slide: Option<Scroll>) -> Result<bool> {
        if paging || !self.session.document().facts().has_swallows_scroll {
            return Ok(false);
        }
        self.after_slide(slide, |controls, scene, _| {
            scene.targets.get(scene.root as usize).is_some_and(|t| t.swallows_in_tree) && controls.wheel_blocked(scene, point)
        })
    }

    /// True when a swipe or wheel that starts at `point` must not page a `Pager`:
    /// the topmost drawn view there is flagged `blocksPaging`, or is inside one.
    pub fn paging_blocked(&mut self, point: Point, slide: Option<Scroll>) -> Result<bool> {
        if !self.session.document().facts().has_blocks_paging {
            return Ok(false);
        }
        self.after_slide(slide, |controls, scene, _| {
            scene.targets.get(scene.root as usize).is_some_and(|t| t.blocks_paging_in_tree) && controls.paging_blocked(scene, point)
        })
    }

    pub fn wheel_hit(&mut self, point: Option<Point>, horizontal: bool, bounce: bool, slide: Option<Scroll>) -> Result<Option<u32>> {
        let Some(point) = point else {
            return Ok(crate::controls::page::ControlPage::keyboard_scroll(&mut self.layout, horizontal));
        };
        let can_bypass = self
            .interaction
            .as_ref()
            .is_none_or(|state| state.revision != self.revision && !state.view.has_host_pins());
        if can_bypass
            && let Some(found) = crate::controls::page::ControlPage::wheel_hit_direct(
                &self.session,
                &mut self.layout,
                point,
                horizontal,
                bounce,
                slide,
            )?
        {
            return Ok(found);
        }
        self.after_slide(slide, |_, scene, _| {
            let matches = |index: usize, elastic: bool| {
                let target = &scene.targets[index];
                let policy = &target.scroll_policy;
                target.scroll.is_some_and(|s| s.horizontal == horizontal && !(horizontal && policy.pager)
                    && if elastic { policy.elastic_start || policy.elastic_end } else { s.furthest > 0. })
            };
            let mut walk = crate::controls::hit::HitWalk::default();
            for elastic in [false, true] {
                if elastic && !bounce { break; }
                if let Some(hit) = walk.first(&scene.tree, scene.root, point, |hit| matches(hit.instance as usize, elastic)) {
                    return Some(hit.instance);
                }
            }
            None
        })
    }

    pub fn scroll_frame(&mut self, instance: u32, slide: Option<Scroll>) -> Result<Option<crate::model::Frame>> {
        self.layout.follow_page();
        let Some(scroll) = self.layout.element(instance as usize) else { return Ok(None) };
        let tree = &self.layout.layout.tree;
        let mut path = std::iter::successors(Some(scroll), |&e| Some(tree.n(e).parent).filter(|&e| e != crate::layout::tree::NIL));
        if self.layout.tilts.is_empty() && !path.any(|e| crate::controls::page::moves_content(&self.layout, e)) {
            return Ok(Some(self.layout.frame_after(scroll, slide)));
        }
        self.sync_controls()?;
        Ok(self.interaction.as_ref().and_then(|state| state.view.slid_frame(instance, slide)))
    }

    pub fn text_hit(&mut self, point: Point) -> Result<Option<crate::controls::hit::Hit>> {
        self.transformed_text_hit(point, &[], |_, _, _| true)
    }

    pub fn transformed_text_hit(
        &mut self,
        point: Point,
        transforms: &[(u32, [f64; 9])],
        accepts: impl Fn(&Session<'_>, u32, &crate::controls::batch::Target) -> bool,
    ) -> Result<Option<crate::controls::hit::Hit>> {
        self.sync_controls()?;
        let view = &mut self.interaction.as_mut().ok_or(Error::PageFault)?.view;
        view.with_hit_poses(transforms, |scene| {
            crate::controls::hit::HitWalk::default().first(&scene.tree, scene.root, point, |hit| {
                let target = &scene.targets[hit.instance as usize];
                target.takes_text && (!target.is_text || accepts(&self.session, hit.instance, target))
            }).filter(|hit| {
                let target = &scene.targets[hit.instance as usize];
                target.is_text && !target.control.busy
            })
        }).ok_or(Error::PageFault)
    }

    fn after_slide<T>(
        &mut self,
        slide: Option<Scroll>,
        ask: impl FnOnce(&mut Controls, &crate::controls::batch::Scene<'_>, &Session<'_>) -> T,
    ) -> Result<T> {
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        let at = slide.map_or(usize::MAX, |slide| slide.instance as usize);
        let still = scene.tree.nodes.get(at).and_then(|node| node.scroll_offset);
        if let (Some(slide), Some(offset)) = (slide, still) {
            scene.tree.nodes[at].scroll_offset = Some(Point { x: offset.x, y: offset.y + slide.distance });
        }
        let answer = ask(&mut state.controls, &scene, &self.session);
        if still.is_some() {
            scene.tree.nodes[at].scroll_offset = still;
        }
        Ok(answer)
    }

    pub fn hits_at(&mut self, point: Point) -> Result<Vec<crate::controls::hit::Hit>> {
        self.transformed_hits_at(point, &[])
    }

    pub fn transformed_hits_at(&mut self, point: Point, transforms: &[(u32, [f64; 9])]) -> Result<Vec<crate::controls::hit::Hit>> {
        self.sync_controls()?;
        let view = &mut self.interaction.as_mut().ok_or(Error::PageFault)?.view;
        view.with_hit_poses(transforms, |scene| {
            let mut hits = Vec::new();
            crate::controls::hit::HitWalk::default().first(&scene.tree, scene.root, point, |hit| {
                hits.push(hit);
                false
            });
            hits
        }).ok_or(Error::PageFault)
    }

    pub fn hit_target(
        &mut self,
        point: Point,
        mut accepts: impl FnMut(u32, &crate::controls::batch::Target) -> bool,
    ) -> Result<Option<crate::controls::hit::Hit>> {
        self.after_slide(None, |_, scene, _| {
            crate::controls::hit::HitWalk::default().first(&scene.tree, scene.root, point, |hit| {
                accepts(hit.instance, &scene.targets[hit.instance as usize])
            })
        })
    }

    fn hit_where(
        &mut self,
        slide: Option<Scroll>,
        point: Point,
        accepts: impl Fn(u8, crate::controls::widgets::Control) -> bool,
    ) -> Result<Option<crate::controls::hit::Hit>> {
        self.after_slide(slide, |_, scene, session| {
            crate::controls::hit::HitWalk::default().first(&scene.tree, scene.root, point, |hit| {
                let at = hit.instance as usize;
                accepts(session.instances()[at].kind, scene.targets[at].control)
            })
        })
    }

    pub fn shows_busy(&mut self) -> Result<bool> {
        self.speech.is_busy(&self.session)
    }

    pub fn announce(&mut self, text: &str) {
        self.speech.said.add(text);
    }

    pub fn speech(&mut self, frame: u32, time: f64, is_covered: bool) -> Result<access::Speech> {
        if !self.surface.accessibility {
            self.speech.said.clear();
            return Ok(access::Speech::default());
        }
        self.speech.told(&self.session, frame, time, is_covered)
    }

    pub fn read_accessibility(&mut self) -> Result<Vec<AccessNode>> {
        let focus = self.interaction.as_ref().and_then(|state| state.controls.focus);
        self.layout.access(&self.session, &access::Unattended, focus)
    }

    pub fn foreground_hit(&mut self, point: Point) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .is_some_and(|state| state.view.foreground_hit(point)))
    }

    pub fn hides_native(&mut self, instance: u32) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.hides_native(instance, |_| true)))
    }

    pub fn cursor_at(&mut self, point: Point, button_pointer: bool) -> Result<Option<&str>> {
        self.sync_controls()?;
        if self.layout.holds_tab() {
            return Ok(Some(CursorName::ClosedHand.as_str()));
        }
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.cursor_at(point, button_pointer)))
    }

    pub fn cursor_kind_at(&mut self, point: Point, button_pointer: bool) -> Result<Option<u32>> {
        Ok(self
            .cursor_at(point, button_pointer)?
            .map(cursor_kind))
    }

    pub fn tooltip_at(&mut self, point: Point) -> Result<Option<&str>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.tooltip_at(point)))
    }

    pub fn tooltip_target_at(
        &mut self,
        point: Point,
    ) -> Result<Option<(crate::identity::InstanceId, crate::model::Frame)>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.tooltip_target_at(point)))
    }

    pub fn mark_misspelled(
        &mut self,
        field: crate::identity::InstanceId,
        text: &str,
        marks: &[std::ops::Range<usize>],
    ) -> Result<()> {
        self.host_changed |= self.layout.mark_misspelled(&self.session, field, text, marks)?;
        Ok(())
    }

    pub fn tooltip_for_identity(
        &mut self,
        identity: crate::identity::InstanceId,
    ) -> Result<Option<(&str, crate::model::Frame)>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.tooltip_for_identity(identity)))
    }

    pub fn hover_moves(&mut self, point: Point, slide: Option<(u32, f64)>) -> Result<bool> {
        self.sync_controls()?;
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let mut scene = interaction.view.scene().ok_or(Error::PageFault)?;
        Ok(interaction.controls.hears_hover(&scene) && interaction.controls.hover_moves(&mut scene, point, slide))
    }

    pub fn set_keeps_hovered(&mut self, on: bool) {
        self.interaction.get_or_insert_with(Box::default).controls.keeps_hovered = on;
    }

    pub fn set_keeps_tooltip(&mut self, on: bool) {
        let tips = &mut self.interaction.get_or_insert_with(Box::default).controls.tips;
        if tips.is_some() != on {
            *tips = on.then(Default::default);
        }
    }

    pub fn edit_offer(
        &self,
        field: crate::identity::InstanceId,
        edit: &crate::controls::field::TextEdit,
        correction: Option<Correction>,
    ) -> Result<EditOffer> {
        use crate::controls::edit_menu::{EditCommand, OfferedCommand};
        let instances = self.session.instances();
        let index = instances.iter().position(|node| node.identity == field).ok_or(Error::InvalidReference)?;
        let is_code = Kind::from_code(instances[index].kind) == Some(Kind::CodeField);
        let is_secret = access::is_secret(&self.session, index as u32)?;
        let correction = correction.filter(|_| !is_code && !is_secret);
        let commands = correction.as_ref().map_or_else(|| EditCommand::EDITING.to_vec(), Correction::commands);
        let offered = |command: EditCommand| OfferedCommand {
            title: command.title(|key| self.session.translation(key).map(str::to_owned)),
            enabled: if is_code { command == EditCommand::Paste } else { command.works_on(edit, is_secret) },
            command,
        };
        Ok(EditOffer { commands: commands.into_iter().map(offered).collect(), correction })
    }

    pub fn show_edit_menu(&mut self, click: Point, offer: EditOffer, widest_title: f64) {
        let menu = EditMenu::new(click, offer, widest_title, self.surface.viewport, self.surface.right_to_left);
        let state = self.interaction.get_or_insert_with(Box::default);
        if let Some(tips) = &mut state.controls.tips {
            tips.leave_for_menu();
        }
        state.edit_menus.show(menu, click);
    }

    pub fn edit_menus(&mut self) -> &mut EditMenus {
        &mut self.interaction.get_or_insert_with(Box::default).edit_menus
    }

    pub fn tooltip(&self) -> Option<crate::controls::tooltip::ShownTooltip<'_>> {
        let view = &self.interaction.as_ref()?.view;
        self.tips()?.current(|id| view.tooltip_for_identity(id).map(|(text, _)| text))
    }

    fn tips(&self) -> Option<&crate::controls::tooltip::TooltipState> {
        self.interaction.as_ref()?.controls.tips.as_ref()
    }

    fn follow_tooltip(&mut self, now: f64) -> Result<()> {
        if !self.tips().and_then(|tips| tips.next_due()).is_some_and(|due| now >= due) {
            return Ok(());
        }
        self.sync_controls()?;
        if let Some(state) = &mut self.interaction
            && let Some(tips) = &mut state.controls.tips
        {
            tips.advance(now);
        }
        Ok(())
    }

    fn places(&self) -> [u64; 2] {
        [self.session.revision(), self.layout.layout.tree.shape()]
    }

    fn follow_places(&mut self) -> Result<()> {
        let Some(is_shown) = self.tips().map(|tips| tips.is_shown()) else {
            return Ok(());
        };
        let is_moving = self.layout.is_moving() || self.slides.moving() || self.layout.has_entrances();
        let places = self.places();
        let is_new = self.interaction.as_mut().is_some_and(|state| state.resting.stir(places, is_moving));
        if !is_shown {
            return Ok(());
        }
        self.sync_controls()?;
        if is_new
            && let Some(Interaction { controls, view, .. }) = self.interaction.as_deref_mut()
            && let Some(tips) = &mut controls.tips
        {
            tips.follow(|id, point| view.is_over(id, point));
        }
        Ok(())
    }

    fn look_again(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(point) = self.interaction.as_ref().and_then(|state| state.controls.resting_pointer()) else {
            return Ok(());
        };
        let (is_moving, due) = self.motion_schedule();
        let draws_soon = is_moving || due - surface.now <= 1. / 30.;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        if !state.resting.looks_again(point, surface.now, draws_soon) {
            return Ok(());
        }
        self.failed = true;
        let result = catch_unwind(AssertUnwindSafe(|| {
            self.sync_controls()?;
            let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
            let scene = state.view.scene().ok_or(Error::PageFault)?;
            if state.controls.look_again(&scene, point, surface.now) {
                let captured = state.controls.capture(&mut self.session);
                self.present_with_field(surface, host, false, None, Some(captured))?;
            }
            let places = self.places();
            self.interaction.as_mut().ok_or(Error::PageFault)?.resting.settle(places);
            Ok(())
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        result
    }

    pub fn allow_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<&str>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.allow_for_identity(id)))
    }

    pub fn sync_field_allow(
        &mut self,
        id: crate::identity::InstanceId,
        edit: &mut crate::controls::field::TextEdit,
    ) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.sync_field_allow(id, edit)))
    }

    pub fn allows_field_text(
        &mut self,
        id: crate::identity::InstanceId,
        text: &str,
    ) -> Result<bool> {
        let pattern = self.allow_for_identity(id)?.unwrap_or("");
        Ok(crate::controls::filter::allows(pattern, text))
    }

    pub fn content_type_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<crate::controls::batch::TextContentType>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.content_type_for_identity(id)))
    }

    pub fn has_morph_radius(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_morph_radius()))
    }

    pub fn has_embed_state(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_embed_state()))
    }

    pub fn embed_state(
        &mut self,
        instance: u32,
    ) -> Result<Option<&crate::controls::child_document::ChildValue>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.embed_state(instance)))
    }

    pub fn embed_state_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<&crate::controls::child_document::ChildValue>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.embed_state_for_identity(id)))
    }

    pub fn morph_radius_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<crate::controls::batch::MorphRadius>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.morph_radius_for_identity(id)))
    }

    pub fn morph_corner_radius_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
        layer_radius: f64,
    ) -> Result<Option<f64>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.morph_corner_radius_for_identity(id, layer_radius)))
    }

    pub fn has_declines_focus(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_declines_focus()))
    }

    pub fn declines_focus_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.declines_focus_for_identity(id)))
    }

    pub fn declines_focus_at(&mut self, point: Point) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .is_some_and(|state| state.view.declines_focus_at(point)))
    }

    pub fn tooltip_regions(
        &mut self,
        clip: crate::model::Frame,
    ) -> Result<Vec<crate::controls::tooltip::TooltipRegion>> {
        self.slid_tooltip_regions(clip, None)
    }

    pub fn slid_tooltip_regions(
        &mut self,
        clip: crate::model::Frame,
        slide: Option<(u32, f64)>,
    ) -> Result<Vec<crate::controls::tooltip::TooltipRegion>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .map(|state| state.view.slid_tooltip_regions(clip, slide))
            .unwrap_or_default())
    }

    pub fn has_text_action(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_text_actions()))
    }

    pub fn has_selectable_text(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_selectable_text()))
    }

    pub fn selectable_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<crate::controls::batch::TextSelectionMode>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.selectable_for_identity(id)))
    }

    pub fn selectable_text_at(
        &mut self,
        point: Point,
    ) -> Result<Option<crate::controls::batch::SelectableTextTarget>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.selectable_text_at(point)))
    }

    pub fn move_disabled_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.move_disabled_for_identity(id)))
    }

    pub fn is_movable_row_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.is_movable_row_for_identity(id)))
    }

    pub fn movable_range_for_loop(
        &mut self,
        loop_id: crate::identity::InstanceId,
        index: usize,
        reach: usize,
    ) -> Result<Option<std::ops::RangeInclusive<usize>>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.movable_range_for_loop(loop_id, index, reach)))
    }

    pub fn has_look_handlers(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.has_look_handlers()))
    }

    pub fn look_handler_for_identity(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<crate::model::ActionId>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.look_handler_for_identity(id)))
    }

    pub fn look_target_at(
        &mut self,
        point: Point,
    ) -> Result<Option<crate::controls::batch::LookTarget>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.look_target_at(point)))
    }

    pub fn perform_look(
        &mut self,
        id: crate::identity::InstanceId,
        look: crate::controls::pointer_lock::Look,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        if self.failed {
            return Err(Error::PageFault);
        }
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<bool> {
            self.sync_controls()?;
            let Some((instance, disabled, busy, _action)) = self
                .interaction
                .as_ref()
                .and_then(|state| state.view.look_target_state(id))
            else {
                return Ok(false);
            };
            if look.locked && (disabled || busy) {
                return Ok(false);
            }
            let captured = self
                .interaction
                .as_ref()
                .map(|state| state.controls.capture(&mut self.session));
            let before = self.session.revision();
            let args = [
                Input::Double(look.dx),
                Input::Double(look.dy),
                Input::Bool(look.locked),
            ];
            self.session.step(&[Event::ActivateWith {
                instance,
                property: crate::controls::pointer_lock::ON_LOOK,
                arguments: &args,
            }])?;
            if self.session.revision() != before {
                self.pager_turns.clear();
                self.present_with_field(self.surface, host, false, None, captured)?;
            }
            Ok(true)
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        if matches!(result, Ok(true)) {
            self.leave_unseen_focus(host)?;
        }
        result
    }

    pub fn text_action_handler(
        &mut self,
        id: crate::identity::InstanceId,
    ) -> Result<Option<crate::controls::text_actions::TextActionHandler>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.text_action_handler(id)))
    }

    pub fn text_action_target_at(
        &mut self,
        point: Point,
    ) -> Result<Option<crate::controls::text_actions::TextActionTarget>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_mut()
            .and_then(|state| state.view.text_action_target_at(point)))
    }

    pub fn hovered_text_action(&self) -> Option<&crate::controls::text_actions::TextActionHit> {
        self.interaction
            .as_ref()
            .and_then(|state| state.text_action_hover.current())
    }

    pub fn perform_text_action(
        &mut self,
        hit: &crate::controls::text_actions::TextActionHit,
        phase: &str,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        if self.failed {
            return Err(Error::PageFault);
        }
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<bool> {
            self.sync_controls()?;
            let Some((disabled, busy, handler)) = self
                .interaction
                .as_ref()
                .and_then(|state| state.view.text_action_target_state(hit.target))
            else {
                return Ok(false);
            };
            if phase != "exit" && (disabled || busy) {
                return Ok(false);
            }
            let captured = self
                .interaction
                .as_ref()
                .map(|state| state.controls.capture(&mut self.session));
            let before = self.session.revision();
            hit.payload.with_input(|payload| {
                let args = [
                    Input::Text(phase),
                    Input::Text(hit.id.as_str()),
                    payload,
                    Input::Double(hit.frame.x),
                    Input::Double(hit.frame.y),
                    Input::Double(hit.frame.width),
                    Input::Double(hit.frame.height),
                ];
                self.session.step(&[Event::ActivateWith {
                    instance: handler.owner_instance,
                    property: crate::controls::text_actions::ON_TEXT_ACTION,
                    arguments: &args,
                }])
            })?;
            if self.session.revision() != before {
                self.pager_turns.clear();
                self.present_with_field(self.surface, host, false, None, captured)?;
            }
            Ok(true)
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        if matches!(result, Ok(true)) {
            self.leave_unseen_focus(host)?;
        }
        result
    }

    pub fn reveal_spoiler(
        &mut self,
        target: crate::identity::InstanceId,
        frame: crate::model::Frame,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        let hit = crate::controls::text_actions::TextActionHit::new(target, 0, "spoiler")
            .with_frame(frame);
        self.perform_text_action(&hit, "reveal", host)
    }

    pub fn update_text_action_hover(
        &mut self,
        next: Option<crate::controls::text_actions::TextActionHit>,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        if self.failed {
            return Err(Error::PageFault);
        }
        self.sync_controls()?;
        let Some(transition) = self
            .interaction
            .as_mut()
            .and_then(|state| state.text_action_hover.update(next))
        else {
            return Ok(false);
        };
        let mut dispatched = false;
        if let Some(old) = transition.exit {
            dispatched |= self.perform_text_action(&old, "exit", host)?;
        }
        if let Some(now) = transition.enter {
            dispatched |= self.perform_text_action(&now, "enter", host)?;
        }
        Ok(dispatched)
    }

    pub fn menu_frame(&mut self, row: usize) -> Option<Frame> {
        use crate::layout::tree::{Kind, NIL};
        let at = self.named_instance(&format!("menu.{row}"))?;
        let mut frame = self.control_frame(at).ok()?;
        let tree = &self.layout.layout.tree;
        let mut e = self.layout.element(at as usize)?;
        while tree.n(e).parent != NIL {
            e = tree.n(e).parent;
            if tree.n(e).kind == Kind::Scroll {
                if let Some(goal) = self.layout.scroll_goal(e) {
                    frame.y += self.layout.layout.offset(e).y - goal;
                }
                break;
            }
        }
        Some(frame)
    }

    pub fn menu_rows(&mut self, entries: &[crate::controls::submenu::Entry], at: Point, highlight: bool) -> Result<crate::controls::submenu::Rows> {
        let mut frames = vec![None; entries.len()];
        self.sync_controls()?;
        let state = self.interaction.as_ref().ok_or(Error::PageFault)?;
        let size = self.surface.viewport;
        let viewport = Frame { width: size.width, height: size.height, ..Default::default() };
        for index in 0..self.session.instances().len() {
            let Some(e) = self.layout.element(index) else { continue };
            let name = self.layout.id(&self.session, e);
            let Some(suffix) = name.strip_prefix("menu.") else { continue };
            if suffix.starts_with('0') && suffix.len() > 1 || !suffix.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                continue;
            }
            let Some(row) = suffix.parse::<usize>().ok().filter(|&i| i < entries.len()) else { continue };
            if frames[row].is_none() && entries[row].selectable {
                frames[row] = state.view.popover_anchor(index as u32, None, viewport);
            }
        }
        Ok(crate::controls::submenu::rows(entries, at, highlight, |i| frames[i]))
    }

    pub fn popover_anchor(&mut self, id: &str) -> Result<Option<crate::model::Frame>> {
        self.slid_popover_anchor(id, None)
    }

    pub fn slid_popover_anchor(&mut self, id: &str, slide: Option<Scroll>) -> Result<Option<Frame>> {
        self.sync_controls()?;
        let size = self.surface.viewport;
        let viewport = Frame { width: size.width, height: size.height, ..Default::default() };
        let view = &self.interaction.as_ref().ok_or(Error::PageFault)?.view;
        for (instance, item) in self.session.instances().iter().enumerate() {
            let properties = item.properties.slice(self.session.properties()).ok_or(Error::InvalidReference)?;
            if crate::controls::links::is_named(self.session.values(), properties, id)?
                && let Some(anchor) = view.visible_popover_anchor(instance as u32, viewport, slide)
            {
                return Ok(Some(anchor));
            }
        }
        Ok(None)
    }

    pub fn hosted_popover_anchor(&mut self, host: u32, inside: crate::model::Frame) -> Result<Option<crate::model::Frame>> {
        self.anchor(host, Some(inside))
    }

    pub fn anchor(&mut self, instance: u32, inside: Option<crate::model::Frame>) -> Result<Option<crate::model::Frame>> {
        self.sync_controls()?;
        let size = self.surface.viewport;
        let viewport = crate::model::Frame { width: size.width, height: size.height, ..Default::default() };
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.popover_anchor(instance, inside, viewport)))
    }

    pub fn take_unhandled_link(&mut self) -> Option<String> {
        self.interaction.as_mut()?.actions.unhandled_link.take()
    }

    pub fn takes_drops(&mut self) -> Result<bool> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| state.view.takes_drops()))
    }

    pub fn drop_shield(&mut self, bounds: crate::model::Frame) -> Result<Option<DropShield>> {
        self.sync_controls()?;
        Ok(self
            .interaction
            .as_ref()
            .and_then(|state| state.view.drop_shield(bounds, |_| true)))
    }

    pub fn drag_over(
        &mut self,
        point: Point,
        contents: &DropContents,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        self.step(&[], &[], surface, host)?;
        if contents.kinds.is_empty() {
            return Ok(false);
        }
        if self.move_drag(Some(point), contents, surface, host)? {
            self.move_drag(Some(point), contents, surface, host)?;
        }
        Ok(self
            .interaction
            .as_ref()
            .is_some_and(|state| !state.drops.is_empty()))
    }

    pub fn drag_left(
        &mut self,
        contents: &DropContents,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        self.step(&[], &[], surface, host)?;
        self.move_drag(None, contents, surface, host)?;
        Ok(())
    }

    pub fn drop_at(
        &mut self,
        point: Point,
        contents: &DropContents,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        self.step(&[], &[], surface, host)?;
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let target = state
            .view
            .drop_target(point, |target| lands(target, contents.kinds));
        self.report_drag(target, Vec::new(), contents, surface, host)?;
        Ok(target.is_some())
    }

    fn move_drag(
        &mut self,
        point: Option<Point>,
        contents: &DropContents,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let kinds = contents.kinds;
        let under = point.and_then(|point| {
            state
                .view
                .drop_target(point, |target| accepts(target, kinds))
        });
        let chain = state.view.drop_chain(under, kinds);
        self.report_drag(None, chain, contents, surface, host)
    }

    fn report_drag(
        &mut self,
        dropped: Option<u32>,
        chain: Vec<crate::identity::InstanceId>,
        contents: &DropContents,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<bool> {
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let change = state.drops.change(&chain, self.session.instances());
        let calls = change.calls(dropped, state.view.targets());
        if !calls.is_empty() {
            let captured = state
                .controls
                .capture(&mut self.session);
            let ran = Session::project_with(
                self,
                |page| &mut page.session,
                |page| {
                    let session = &mut page.session;
                    contents.report(&calls, session.trust(), |events| session.step(events))?;
                    page.pager_turns.clear();
                    page.present_with_field(surface, host, false, None, Some(captured))
                },
            );
            self.failed |= matches!(ran, Err(Error::PageFault));
            ran?;
        }
        if let Some(state) = &mut self.interaction {
            state.drops.hold(chain);
        }
        Ok(!change.is_empty())
    }

    pub fn link_frames(&mut self, row: u32, host: &mut impl TextHost) -> Result<Vec<Option<Frame>>> {
        let Some(node) = self.access.get(row as usize) else { return Ok(Vec::new()) };
        let links = access::text_links(&self.session, &self.layout, node)?;
        if links.is_empty() {
            return Ok(Vec::new());
        }
        match self.layout.text_spot(&self.session, node.instance, Point::default())? {
            Some(spot) => Ok(host.link_frames(spot, &links, &self.session)),
            None => Ok(vec![None; links.len()]),
        }
    }

    pub fn time_frames(&self, row: u32, host: &mut impl TextHost) -> Result<Vec<Frame>> {
        let Some(node) = self.access.get(row as usize) else { return Ok(Vec::new()) };
        access::time_frames(&self.session, &self.layout, node, host)
    }

    pub fn mark_found(&mut self, marks: &[FoundMark]) {
        self.host_changed |= self.layout.mark_found(marks);
    }

    pub fn shown_text(&self, instance: u32, host: &mut impl TextHost) -> Result<Option<ShownText>> {
        let spot = self.layout.text_spot(&self.session, instance, Point::default())?;
        Ok(spot.and_then(|spot| host.shown_text(spot, &self.session)))
    }

    pub fn token_frames(&mut self, row: u32, host: &mut impl TextHost) -> Result<Option<access::TokenFrames>> {
        let Some(node) = self.access.get(row as usize).filter(|node| node.role == access::Role::Tokens) else { return Ok(None) };
        self.layout.measure_tokens(&self.session, host)?;
        Ok(self.layout.token_frames(&self.session, node.instance))
    }

    fn sync_controls(&mut self) -> Result<()> {
        let interaction = self.interaction.get_or_insert_with(Box::default);
        if interaction.revision != self.revision || !self.layout.tilts.is_empty() {
            interaction.view.sync(&self.session, &mut self.layout)?;
            interaction.revision = self.revision;
        }
        Ok(())
    }

    pub fn tab_stop(&mut self, current: Option<u32>, forward: bool) -> Result<Option<u32>> {
        self.sync_controls()?;
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = interaction.view.scene().ok_or(Error::PageFault)?;
        Ok(crate::controls::keyboard::FocusOrder::step(
            scene.focus_order, scene.focus_left_out, current, forward,
        ))
    }

    pub fn tab_reveal(&mut self, at: u32) -> Result<Vec<(u32, f64)>> {
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let mut scene = state.view.scene().ok_or(Error::PageFault)?;
        let mut steps = Vec::new();
        scene.reveal_focus(at, |_, scroll, delta| steps.push((scroll, delta)));
        Ok(steps)
    }

    pub fn tab_visible(&mut self, at: u32) -> bool {
        self.layout.element(at as usize).is_some_and(|e| !self.layout.is_out_of_sight(e))
    }

    pub fn tab_ring(&mut self, at: u32) -> Option<crate::controls::focus::Ring> {
        self.sync_controls().ok()?;
        let scene = self.interaction.as_mut()?.view.scene()?;
        let corner = scene.targets.get(at as usize)?.corner_radius;
        scene.ring(at, corner, |index| scene.focus_frame(index))
    }

    pub fn focused_identity(&mut self) -> Option<crate::identity::InstanceId> {
        self.sync_controls().ok()?;
        let focus = self.interaction.as_ref()?.controls.focus?;
        self.session.instances().get(focus as usize).map(|node| node.identity)
    }

    pub fn typing(&mut self) -> Option<&mut crate::controls::typing::Typing> {
        self.interaction.as_mut()?.typing.as_mut()
    }

    pub fn press_field(&mut self, room: Option<FieldRoom>, before: Option<InstanceId>, is_held: bool, now: f64) {
        let focused = self.focused_identity();
        if let Some(typing) = self.typing().filter(|typing| Some(typing.identity) == focused) {
            typing.drag.press(room.filter(|_| before == focused).map(|room| room.view), is_held, now);
        }
    }

    pub fn drag_field(
        &mut self,
        point: Point,
        now: f64,
        room: fn(&PageLayout) -> Option<FieldRoom>,
        spot: fn(&PageLayout, Point, bool) -> Option<usize>,
    ) -> Option<usize> {
        let identity = self.layout.focused_field()?.1.identity;
        let typing = self.interaction.as_mut()?.typing.as_mut().filter(|typing| typing.identity == identity && typing.drag.is_held())?;
        let point = typing.drag.pull(room(&self.layout), typing.editor.edit.multiline, point, now);
        spot(&self.layout, point, typing.drag.paragraph.is_some())
    }

    pub fn holds_token(&self) -> bool {
        self.layout.holds_token()
    }

    pub fn token_has_focus(&self) -> bool {
        self.focus().is_some_and(|instance| self.layout.has_tokens(&self.session, instance))
    }

    fn sync_token_editor(&mut self) {
        let Some(interaction) = self.interaction.as_mut() else { return };
        let Some(instance) = interaction.controls.focus else { return };
        if !self.layout.has_tokens(&self.session, instance) {
            return;
        }
        let Some(active) = self.layout.active_field(instance) else {
            interaction.typing = None;
            return;
        };
        let system = if cfg!(windows) {
            crate::controls::input_keys::System::Windows
        } else {
            crate::controls::input_keys::System::Linux
        };
        let typing = interaction.typing.insert(crate::controls::typing::Typing::new(
            active.identity,
            active.edit.committed_text(),
            false,
            0,
            system,
        ));
        let to = if active.token.is_some() { 0 } else { typing.editor.edit.length() };
        typing.editor.edit.select(to, to);
        typing.keep_side();
    }

    pub fn field_edit(&self) -> Option<&crate::controls::field::TextEdit> {
        let state = self.interaction.as_ref()?;
        let focused = state.controls.focused(self.session.instances())?;
        state.typing.as_ref().filter(|typing| typing.identity == focused).map(|typing| &typing.editor.edit)
    }

    fn field_to_focus(&mut self, place: Option<usize>, press: Option<crate::controls::typing::Press>) -> Result<(Option<u32>, bool)> {
        self.sync_controls()?;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let (None, Some(press)) = (place, press) else {
            let targets = state.view.targets().iter().enumerate();
            let mut fields = targets.filter(|(_, target)| target.control.kind == crate::controls::widgets::Kind::Field);
            return Ok((place.and_then(|place| fields.nth(place)).map(|(id, _)| id as u32), true));
        };
        let (point, focus) = (press.point, state.controls.focus);
        let mut control = state.view.scene().ok_or(Error::PageFault)?.control_under(point);
        let mut is_beside = false;
        if let Some(id) = control.filter(|&id| self.is_code(id)) {
            control = self.code_cell(id, point)?.map(|_| id);
            is_beside = control.is_none() && !self.acts_around(id);
        }
        let instances = self.session.instances();
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().ok_or(Error::PageFault)?;
        if let Some(field) = control.filter(|&id| scene.opens_field(instances, id)) {
            return Ok((Some(field), true));
        }
        let is_time = control.is_some_and(|id| instances[id as usize].kind == crate::layout::tree::Kind::TimePicker as u8);
        if is_time || state.view.declines_focus_at(point) {
            return Ok((focus, false));
        }
        let is_free = is_beside || control.is_none()
            && self.pointer_route_with_platform(point, true, false, false, |_, _| false)? == crate::controls::page::PointerRoute::Page;
        let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let scene = state.view.scene().filter(|_| is_free);
        Ok((scene.and_then(|scene| scene.field_near(self.session.instances(), point)), false))
    }

    pub fn type_into<'t>(
        &mut self,
        input: crate::controls::typing::Typed<'t>,
        rules: &impl crate::controls::characters::Characters,
        rows: &crate::controls::typing::Rows,
        system: crate::controls::input_keys::System,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<crate::controls::typing::Outcome<'t>> {
        let mut outcome = self.type_in(input, rules, rows, system, surface, host)?;
        let turned = self.turn_entry();
        outcome.reports.splice(..0, turned);
        Ok(outcome)
    }

    fn type_in<'t>(
        &mut self,
        input: crate::controls::typing::Typed<'t>,
        rules: &impl crate::controls::characters::Characters,
        rows: &crate::controls::typing::Rows,
        system: crate::controls::input_keys::System,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<crate::controls::typing::Outcome<'t>> {
        use crate::controls::{field_display::FieldUpdate, typing::{Outcome, Typed, Typing}};
        self.step(&[], &[], surface, host)?;
        self.sync_controls()?;
        let (mut committed, mut takes_press, mut part, mut cell) = (None, None, None, None);
        let was = self.focus();
        if let Typed::Focus(place, press) = input {
            let (next, is_under) = self.field_to_focus(place, press)?;
            takes_press = press.map(|_| is_under);
            if let Some(instance) = next.filter(|&instance| is_under && self.is_time(instance)) {
                part = press.map_or(Ok(Some(0)), |press| self.time_part(instance, press.point, host))?;
                if part.is_none() {
                    let is_idle = self.interaction.as_ref().is_none_or(|state| state.controls.focus.is_none());
                    return Ok(Outcome { left: is_idle, ..Outcome::default() });
                }
            }
            if let Some((instance, press)) = next.filter(|&instance| is_under && self.is_code(instance)).zip(press) {
                cell = self.code_cell(instance, press.point)?;
            }
            if next != self.interaction.as_ref().and_then(|state| state.controls.focus) {
                if self.field_edit().is_some_and(|edit| edit.marked().is_some()) {
                    committed = self.type_in(Typed::Unmark, rules, rows, system, surface, host)?.stored;
                }
                let next = self.field_to_focus(place, press)?.0;
                self.move_focus(next, surface, host)?;
                self.sync_controls()?;
                if let Some(state) = &mut self.interaction {
                    state.typing = None;
                }
            }
        }
        if let Some(part) = part {
            return Ok(Outcome { stored: committed, ..self.aim_time(part, surface, host)? });
        }
        if let Some(instance) = self.interaction.as_ref().and_then(|state| state.controls.focus).filter(|&instance| self.is_time(instance)) {
            return self.type_time(instance, input, rules, surface, host);
        }
        if let Some(instance) = self.focus().filter(|&instance| self.is_code(instance)) {
            let outcome = match cell {
                Some(cell) => self.pick_cell(instance, cell, surface, host)?,
                None => self.type_code(instance, input, surface, host)?,
            };
            return Ok(Outcome { stored: committed, ..outcome });
        }
        if let Some(instance) = self.focus().filter(|&instance| self.is_entry(instance)) {
            let outcome = match input {
                Typed::Focus(_, Some(press)) if takes_press == Some(true) => self.point_entry(instance, "click", press, was == Some(instance))?,
                _ => self.type_entry(instance, input, rules, surface, host)?,
            };
            return Ok(Outcome { stored: committed, ..outcome });
        }
        let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
        let focused = interaction.controls.focus.and_then(|id| {
            let target = interaction.view.targets().get(id as usize)?;
            (target.control.kind == crate::controls::widgets::Kind::Field && !target.control.disabled).then_some(id)
        });
        let Some(instance) = focused else {
            return Ok(Outcome { stored: committed, left: takes_press.is_some(), ..Outcome::default() });
        };
        let node = &self.session.instances()[instance as usize];
        let identity = node.identity;
        let props = node.properties.slice(self.session.properties()).ok_or(Error::InvalidReference)?;
        let Some(lines) = typing_lines(&self.session, props) else {
            return Ok(Default::default());
        };
        let binding = props.iter().find(|p| p.key == 37).and_then(|p| p.binding);
        let changes = props.iter().any(|p| p.key == 36 && p.action.is_some());
        let text = self.layout.content(&self.session, instance)?.0;
        let typing = match &mut interaction.typing {
            Some(typing) if typing.identity == identity => {
                typing.follow(rules, &text).map_err(|_| Error::InvalidReference)?;
                typing
            }
            slot => slot.insert(Typing::new(identity, &text, lines > 1, 0, system)),
        };
        let mut outcome = typing
            .apply(rules, rows, system, input)
            .map_err(|_| Error::InvalidReference)?;
        typing.keep_side();
        outcome.stored = committed;
        if outcome.left {
            self.move_focus(None, surface, host)?;
            if let Some(state) = &mut self.interaction {
                state.typing = None;
            }
            return Ok(outcome);
        }
        if !outcome.handled {
            return Ok(outcome);
        }
        self.layout.field_hold = Some((identity, typing.drag.hold()));
        let saved = typing.synced.unsaved(rules, &typing.editor, false).map_err(|_| Error::InvalidReference)?;
        let saved = saved.map(str::to_owned);
        let edit = typing.editor.edit.clone();
        let captured = interaction.controls.capture(&mut self.session);
        if let Some(typed) = saved.as_deref() {
            let value = [crate::session::Input::Text(typed)];
            let mut events = Vec::new();
            match binding {
                Some(slot) => {
                    outcome.stored = Some((slot.0, typed.to_string()));
                    events.push(Event::Set(slot, value[0]));
                }
                None => self.layout.keep_draft(&self.session, instance, typed)?,
            }
            if changes {
                events.push(Event::ActivateWith { instance, property: 36, arguments: &value });
            }
            if !events.is_empty() {
                self.session.step_with_more(&mut self.layout, &events)?;
            }
            if let Some(element) = self.layout.live(identity) {
                self.layout.layout.tree.invalidate_from(element);
            }
        }
        let update = FieldUpdate { identity, edit: &edit, key_window: !surface.inactive };
        self.present_with_field(surface, host, false, Some(update), Some(captured))?;
        self.leave_unseen_focus(host)?;
        outcome.handled = takes_press.unwrap_or(true);
        Ok(outcome)
    }

    fn build_rows_with_fields(&mut self, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let controls = &self.interaction.get_or_insert_default().controls;
        let captured = controls.capture(&mut self.session);
        if self.layout.build_rows_with_fields(&mut self.session)? {
            self.layout.keeps_rows = true;
            let result = self.present_with_field(surface, host, false, None, Some(captured));
            self.layout.keeps_rows = false;
            result?;
        }
        Ok(())
    }

    fn control(
        &mut self,
        inputs: &[TimedInput<'_>],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        tap: impl FnMut(u32, Option<Point>, bool) -> Tap,
    ) -> Result<()> {
        self.failed = true;
        let result = catch_unwind(AssertUnwindSafe(|| -> Result<()> {
            if inputs.iter().any(|input| matches!(input.event, crate::controls::batch::Input::Traverse { .. })) {
                self.build_rows_with_fields(surface, host)?;
            }
            self.sync_controls()?;
            let interaction = self.interaction.as_mut().ok_or(Error::PageFault)?;
            if self.layout.take_jump() {
                interaction.controls.stop_glide();
            }
            for choice in &mut interaction.view.choices {
                choice.scroll(|instance| {
                    let element = self.layout.element(instance as usize).unwrap_or_default();
                    let scene = self.display.drawing();
                    scene.map_or(0., |s| s.segment_offset(&self.layout, element))
                });
            }
            if inputs.iter().any(|input| matches!(input.event, crate::controls::batch::Input::Key(_))) {
                let Size { width, height } = surface.viewport;
                interaction.controls.keys_scroll = crate::controls::batch::KeysScroll {
                    middle: Point { x: width / 2., y: height / 2. },
                    first: self.layout.first_shown_scroll(),
                };
            }
            let stays = matches!(inputs, [TimedInput { event: crate::controls::batch::Input::Traverse { forward }, .. }, ..] if self.layout.tab_in_time(*forward));
            let inputs = if stays { &[] } else { inputs };
            let before = self.session.revision();
            let bars = interaction.controls.bars;
            let previous_focus = interaction.controls.focus;
            let changed = self.session.project(|session| {
                interaction.view.reduces_motion = surface.reduces_motion;
                interaction.controls.reduces_motion = surface.reduces_motion;
                interaction.controls.reduces_transparency = surface.reduces_transparency;
                let time = (!surface.reduces_motion).then_some(surface.now);
                if inputs.iter().any(|input| crate::controls::token_input::follows(input.event)) {
                    self.layout.measure_tokens(session, host)?;
                }
                interaction.view.step(
                    &mut interaction.controls,
                    &mut interaction.actions,
                    session,
                    &mut self.layout,
                    inputs,
                    tap,
                    |spot, session| host.text_press(spot, session),
                )?;
                let mut press_point = interaction.controls.take_press_point();
                let changes = interaction.controls.changes();
                self.follows_pointer = changes.iter().any(|change| matches!(change, Change::Drag { report, .. } if !report.ended));
                let mut changed = interaction.view.row_dirty || before != session.revision();
                for input in inputs {
                    if let crate::controls::batch::Input::Hover { point, .. } = input.event {
                        changed |= self.layout.point_at(Some([point.x, point.y]));
                    }
                }
                let mut redraws = stays;
                let mut chosen = Vec::new();
                let mut picked_values: Vec<(u32, String)> = Vec::new();
                for &change in changes {
                    if let Change::TouchColor { instance, touch } = change
                        && let Some(target) = interaction.view.targets().get(instance as usize)
                        && let Some(element) = self.layout.element(instance as usize)
                        && let Some(scene) = self.display.drawing_mut()
                    {
                        let frame = self.layout.layout.tree.n(element).frame;
                        if let Some(rgb) = scene.touch_color(target.identity, frame, touch) {
                            picked_values.push((instance, format!("#{rgb:06x}")));
                        }
                        redraws = true;
                    }
                    changed |= matches!(
                        change,
                        Change::Focus(_)
                            | Change::PressLook(_)
                            | Change::HoverColor(_)
                            | Change::HoverContent(_)
                            | Change::Uncover { .. }
                    );
                    if let Change::Activate { instance, local: Some(point) } = change
                        && let Some(target) = interaction.view.targets().get(instance as usize)
                        && target.control.kind == crate::controls::widgets::Kind::PieChart
                        && !target.control.disabled
                        && let Some(element) = self.layout.element(instance as usize)
                        && let Some(pie) = self.layout.effects.get(&element).and_then(|fx| fx.pie())
                        && let Some(scene) = self.display.drawing_mut()
                    {
                        let frame = self.layout.layout.tree.n(element).frame;
                        if let Some(sector_id) = scene.click_pie(target.identity, pie, frame, [point.x, point.y], surface.now) {
                            picked_values.push((instance, sector_id));
                        }
                        redraws = true;
                    }
                    if let Change::Preview { instance, fraction } = change
                        && let Some(target) = interaction.view.targets().get(instance as usize)
                        && let Some(scene) = self.display.drawing_mut()
                    {
                        redraws |= scene.preview_bar(target.identity, fraction);
                    }
                    if let Change::PressLook(look) = change {
                        let point = look
                            .and_then(|i| press_point.take_if(|(id, _)| *id == i))
                            .map(|(_, p)| [p.x, p.y]);
                        let look = look.and_then(|i| self.layout.element(i as usize));
                        let scales = !interaction.controls.presses_link();
                        self.layout.show_press(session, look, point, surface.now, surface.reduces_motion, scales)?;
                    }
                    if let Change::TouchTitles { instance, touch } = change {
                        let id = session.instances()[instance as usize].identity;
                        if let Some(scene) = self.display.drawing_mut() {
                            scene.touch_titles(id, touch, time);
                        }
                        redraws = true;
                    }
                    if let Change::RowSwipe(gesture) = change {
                        let targets = interaction.view.targets();
                        let busy = targets.get(gesture.instance as usize).is_none_or(|t| t.control.busy);
                        let (moved, choice) =
                            self.layout.track_row(gesture, session, host, busy, surface.reduces_motion)?;
                        changed |= moved;
                        chosen.extend(choice.map(Change::RevealOption));
                    }
                    if let Change::ScrollByKey { instance, step, glides } = change {
                        let e = self.layout.element(instance as usize).ok_or(Error::InvalidReference)?;
                        self.layout.scroll_by_key(session, e, step, glides);
                        changed = true;
                    }
                    if let Change::Scroll { instance, .. } = change {
                        let e = self
                            .layout
                            .element(instance as usize)
                            .ok_or(Error::InvalidReference)?;
                        self.layout.cancel_scroll(e);
                        self.slides.stop(self.layout.identity(e));
                        changed = true;
                    }
                }
                if !picked_values.is_empty() {
                    let captured = interaction.controls.capture(session);
                    for (instance, value) in picked_values {
                        let has_change = session
                            .instances()
                            .get(instance as usize)
                            .and_then(|entry| entry.properties.slice(session.properties()))
                            .is_some_and(|props| props.iter().any(|p| p.key == 36 && p.action.is_some()));
                        if has_change {
                            session.step(&[Event::ActivateWith {
                                instance,
                                property: 36,
                                arguments: &[crate::session::Input::Text(&value)],
                            }])?;
                            changed = true;
                        }
                    }
                    interaction.controls.rebind(captured, session);
                }
                if !chosen.is_empty() {
                    let captured = interaction.controls.capture(session);
                    let targets = interaction.view.targets();
                    interaction.actions.dispatch(session, targets, &chosen, |_, _, _| Tap::default())?;
                    interaction.controls.rebind(captured, session);
                }
                if let Some(scene) = self.display.drawing_mut() {
                    redraws |= show_switches(&interaction.controls, session, scene);
                }
                let held = interaction.controls.held_titles();
                let held = held.map(|at| session.instances()[at as usize].identity);
                if let Some(scene) = self.display.drawing_mut() {
                    redraws |= scene.let_titles_go(held, time);
                }
                redraws |= self.display.show_thumbs(interaction.controls.thumbs(surface.now));
                redraws |= !self.layout.native_loops && bars != interaction.controls.bars;
                for input in inputs {
                    if let crate::controls::batch::Input::Key(key @ ("left" | "right")) = input.event
                        && let Some(focus) = interaction.controls.focus
                        && let Some(target) = interaction.view.targets().get(focus as usize)
                    {
                        let control = target.control;
                        redraws |= self.layout.move_time_field(key, control.busy, !control.disabled);
                    }
                }
                if redraws {
                    self.layout.redraw();
                }
                Ok(changed || redraws)
            })?;
            use crate::controls::{batch::Input, field_display::FieldUpdate};
            let pending = interaction.controls.pending_field.take().map(|index| inputs[index].event);
            let selected;
            let field = if let Some(Input::Field(update)) = pending {
                Some(update)
            } else if let Some(Input::Traverse { .. }) = pending
                && let Some(instance) = interaction.controls.focus
                && let Some(typing) = &mut interaction.typing
                && typing.can_select_on_tab(previous_focus.and_then(|from| self.layout.active_field(from)))
                && let Some(node) = self.session.instances().get(instance as usize)
                && node.kind == Kind::TextField as u8
                && !access::is_secret(&self.session, instance)?
                && let Some(props) = node.properties.slice(self.session.properties())
                && let Some(lines) = typing_lines(&self.session, props)
            {
                let text = self.layout.content(&self.session, instance)?.0;
                typing.tab_to(node.identity, &text, lines > 1);
                selected = typing.editor.edit.for_display();
                Some(FieldUpdate { identity: node.identity, edit: &selected, key_window: true })
            } else {
                None
            };
            let chose_token = interaction
                .controls
                .changes()
                .iter()
                .any(|change| matches!(change, Change::ChooseToken { .. }));
            if changed || field.is_some() {
                let captured = interaction
                    .controls
                    .capture(&mut self.session);
                self.present_with_field(surface, host, false, field, Some(captured))?;
                if chose_token {
                    self.sync_token_editor();
                }
            }
            Ok(())
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        result?;
        self.leave_unseen_focus(host)
    }

    fn advance(
        &mut self,
        events: &[Event<'_>],
        scrolls: &[Scroll],
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
    ) -> Result<()> {
        surface.validate()?;
        self.follow_tooltip(surface.now)?;
        if let Some(state) = &mut self.interaction {
            if surface.viewport != self.surface.viewport {
                state.edit_menus.resize(surface.viewport);
            }
            state.edit_menus.follow(surface.now, surface.reduces_motion);
        }
        for scroll in scrolls {
            if !scroll.distance.is_finite()
                || self.layout.element(scroll.instance as usize).is_none()
            {
                return Err(Error::InvalidReference);
            }
        }
        let captured = self
            .interaction
            .as_ref()
            .map(|state| state.controls.capture(&mut self.session));
        let prior = self.session.revision();
        self.layout.hear_typing(&self.session, events);
        self.session.step_with_more(&mut self.layout, events)?;
        self.session.keep_animation(std::mem::take(&mut self.host_animation_ms));
        let scene_frame = surface.now > self.surface.now && self.session.scene_moving();
        if surface.now > self.surface.now {
            self.session.advance_scene(surface.now)?;
            self.session.advance_physics(self.display.drawing(), surface.now)?;
        }
        self.pager_turns.clear();
        let mut changed = std::mem::take(&mut self.host_changed)
            || scene_frame
            || prior != self.session.revision()
            || self.display.drawing().and_then(|s| s.next(self.surface.now)).is_some_and(|due| surface.now >= due)
            || self.slides.moving() && self.surface.now != surface.now
            || self.layout.is_moving()
            || self.layout.awaits_rows()
            || self.layout.answers.is_due
            || self.layout.signs.is_due()
            || self.layout.row_drag.as_ref().is_some_and(|drag| drag.moves(self.surface.now))
            || (self.layout.has_entrances() || self.layout.content_moving() || self.layout.answers.moves() || !self.layout.signs.is_empty()) && self.surface.now != surface.now
            || Surface {
                now: surface.now,
                ..self.surface
            } != surface;
        for scroll in scrolls {
            let e = self
                .layout
                .element(scroll.instance as usize)
                .ok_or(Error::InvalidReference)?;
            self.layout.cancel_scroll(e);
            let mut distance = scroll.distance;
            if self.slides.moving()
                && let Some((_, target)) = self
                    .slides
                    .targets(&mut self.layout)
                    .into_iter()
                    .find(|(strip, _)| *strip == e)
            {
                self.slides.stop(self.layout.identity(e));
                distance += target - self.layout.layout.tree.offset(e).x;
            }
            let moved = self.layout.follow_scroll(e, distance);
            changed |= moved;
            if moved && self.layout.layout.tree.n(e).kind == crate::layout::tree::Kind::Scroll {
                let bars = &mut self.interaction.get_or_insert_with(Box::default).controls.bars;
                bars.scrolled = Some((self.layout.identity(e), surface.now));
            }
            if self.looks_ahead {
                self.layout.look_ahead(e, scroll.distance, surface.now - self.surface.now);
            }
        }
        if changed {
            self.present_with_field(surface, host, false, None, captured)?;
            self.leave_unseen_focus(host)?;
        }
        Ok(())
    }

    fn settle<T>(&mut self, result: &Result<T>) {
        self.failed = result.is_err();
        self.retries = !matches!(result, Ok(_) | Err(Error::PageFault));
        if let Some(state) = self.interaction.as_mut().filter(|_| result.is_err()) {
            state.controls.pending_field = None;
        }
    }

    fn leave_unseen_focus(&mut self, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        let Some(state) = &mut self.interaction else { return Ok(()) };
        let removed = std::mem::take(&mut state.controls.focus_is_removed) && state.controls.focus.is_none();
        let closed = state.controls.focus.is_some_and(|instance| self.layout.closes_field(&state.view, instance));
        let focused = state.controls.focus.and_then(|instance| self.layout.element(instance as usize));
        if !removed && !closed && !focused.is_some_and(|e| self.layout.is_out_of_sight(e)) {
            return Ok(());
        }
        self.move_focus(None, self.surface, host)
    }

    fn move_focus(&mut self, next: Option<u32>, surface: Surface, host: &mut (impl TextHost + AccessHost)) -> Result<()> {
        self.failed = true;
        let result = catch_unwind(AssertUnwindSafe(|| {
            let state = self.interaction.as_mut().ok_or(Error::PageFault)?;
            state.controls.set_focus(next);
            let captured = state.controls.capture(&mut self.session);
            self.session.project(|session| {
                state.actions.dispatch(session, state.view.targets(), &[Change::Focus(next)], |_, _, _| Tap::default())
            })?;
            self.present_with_field(surface, host, false, None, Some(captured))
        }))
        .unwrap_or(Err(Error::PageFault));
        self.settle(&result);
        result
    }

    fn present(
        &mut self,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        environment_changed: bool,
    ) -> Result<()> {
        self.present_with_field(surface, host, environment_changed, None, None)
    }

    fn present_with_field(
        &mut self,
        surface: Surface,
        host: &mut (impl TextHost + AccessHost),
        environment_changed: bool,
        field: Option<crate::controls::field_display::FieldUpdate<'_>>,
        captured: Option<CapturedInstances>,
    ) -> Result<()> {
        self.failed = true;
        if let Some(media) = &mut self.media {
            media.follow(surface.now, host);
        }
        self.layout.layout.scale = surface.grid.factor * surface.grid.backing;
        self.layout.layout.interface_scale = surface.grid.factor;
        self.layout.layout.right_to_left = surface.right_to_left;
        self.layout.row_keep = surface.row_keep;
        self.layout.reduces_transparency = surface.reduces_transparency;
        self.layout.fields = surface.fields;
        self.layout.builds_rows_later = true;
        let theme_changed = surface.dark != self.surface.dark;
        if self.revision == 0 {
            self.layout.theme = self.session.theme(surface.dark);
        } else if theme_changed || environment_changed {
            self.layout.sync(&self.session)?;
            self.layout
                .wear(self.session.theme(surface.dark), &self.session)?;
        }
        if self.revision == 0
            || environment_changed
            || theme_changed
            || surface.right_to_left != self.surface.right_to_left
            || surface.fields != self.surface.fields
            || surface.resources != self.surface.resources
            || surface.grid != self.surface.grid
        {
            self.resources = self
                .resources
                .checked_add(1)
                .ok_or(Error::Limit("resources"))?;
            if self.revision != 0 {
                let root = self.layout.root();
                self.layout.layout.tree.invalidate_subtree(root);
            }
        }
        let moment = Moment {
            now: surface.now,
            reduces_motion: surface.reduces_motion,
        };
        self.slides.step(&mut self.layout, moment);
        let focused = match (&captured, &self.interaction) {
            (Some(captured), _) => captured.focused(),
            (None, state) => state.as_ref().and_then(|state| state.controls.focused(self.session.instances())),
        };
        self.layout.keep_focused(focused);
        self.layout.build_more_rows();
        self.session
            .show(&mut self.layout, host, surface.viewport)?;
        self.session.project(|session| {
            for _ in 0..4 {
                if !self.layout.follow_added_tokens(session, host)? {
                    break;
                }
                session.arrange(&mut self.layout, host, surface.viewport)?;
            }
            Ok(())
        })?;
        self.layout.follow_token_rooms(&self.session, self.resources, host)?;
        self.layout.place_held_rows(&mut self.session, host, surface.viewport)?;
        self.session.dispatch_scrolls(&mut self.layout)?;
        let moved = self.layout.move_scrolls(
            &mut self.session,
            host,
            surface.viewport,
            moment,
        )?;
        self.session.dispatch_scrolls(&mut self.layout)?;
        moved.strips.into_iter().for_each(|strip| self.slides.stop(strip));
        self.slides.start(&mut self.layout, &mut self.session, host, surface.viewport, moment)?;
        self.layout.follow_rows(&self.session, host, surface.now, surface.reduces_motion)?;
        self.pager_turns.extend(moved.turns);
        let stage = crate::display::Stage {
            active: !surface.inactive,
            reduces_motion: surface.reduces_motion,
            is_tracking: std::mem::take(&mut self.follows_pointer),
            media_offset: self.media.map_or(0.0, |media| media.offset),
            ..crate::display::Stage::at(surface.now)
        };
        if let Some(state) = &mut self.interaction {
            let (pointed, focus) = match &captured {
                Some(captured) => (captured.pointed(), captured.focus(self.session.instances())),
                None => (state.controls.pointed(self.session.instances()), state.controls.focus),
            };
            self.layout.point(&self.session, pointed)?;
            let in_front = state.typing.as_ref().map(|_| !surface.inactive);
            self.layout.focus_outline_at(&self.session, focus, &mut state.view, surface.now, field, in_front)?;
            self.layout.follow_held_token(&self.session)?;
        }
        self.layout.follow_misspelled(&self.session)?;
        self.layout.outlined_at(surface.now, self.session.revision());
        self.layout.follow_press(&self.session, surface.now)?;
        self.layout.follow_signs(&self.session, surface.now)?;
        let bars = self.interaction.as_ref().map(|state| state.controls.bars).unwrap_or_default();
        self.layout.follow_scrollers(&self.session, bars, surface.now)?;
        if let Some(state) = &mut self.interaction
            && let Some(scene) = self.display.drawing_mut()
        {
            settle_switches(&mut state.controls.switch_choices, &self.session);
            show_switches(&state.controls, &self.session, scene);
        }
        self.place_row(surface.now)?;
        if self.slides.display(&mut self.layout, stage, surface.viewport, surface.grid, &mut self.display)
            && !self.display.skip_field_labels
            && !self.display.flat_dirty
        {
            self.display.append_field_labels(&self.layout, &self.session)?;
        }
        if !self.display.is_complete() {
            return Err(Error::Limit("display layers"));
        }
        if let Some(events) = self
            .display
            .drawing_mut()
            .map(|scene| std::mem::take(&mut scene.timer_events))
            && !events.is_empty()
        {
            static HALF_ARG: [Input<'static>; 1] = [Input::Text("half")];
            static TIMEOUT_ARG: [Input<'static>; 1] = [Input::Text("timeout")];
            let calls: Vec<_> = events
                .into_iter()
                .filter(|note| {
                    self.session
                        .instances()
                        .get(note.instance as usize)
                        .is_some_and(|instance| instance.identity == note.id)
                })
                .map(|note| Event::ActivateWith {
                    instance: note.instance,
                    property: 36,
                    arguments: if note.event == "half" { &HALF_ARG } else { &TIMEOUT_ARG },
                })
                .collect();
            if !calls.is_empty() {
                self.session.step(&calls)?;
            }
        }
        self.layout.look_for_more(&self.session)?;
        if let (Some(state), Some(captured)) = (&mut self.interaction, captured) {
            state.controls.rebind(captured, &mut self.session);
        }
        if surface.accessibility {
            self.access = self.access_rows(host, true)?;
        } else {
            self.access.clear();
        }
        self.surface = surface;
        self.revision = self
            .revision
            .checked_add(1)
            .ok_or(Error::Limit("revision"))?;
        self.follow_places()?;
        self.failed = false;
        Ok(())
    }
}

pub mod hosted;
pub(crate) mod row_drag;

mod code_input;
mod entry_input;
mod time_input;

#[cfg(test)]
mod control_table;

#[cfg(test)]
#[test]
fn a_page_moves_through_a_small_stack() {
    assert!(size_of::<Page<'_>>() <= 5 << 10);
}
