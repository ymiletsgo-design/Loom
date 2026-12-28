use super::actions::{acts, last, offered_actions, properties, waits};
use super::allowed::{Allowed, allowed};
use super::links::{styled, text_links};
use super::segments::segments;
use super::time_fields::word;
use super::{AccessNode, Role, items, key, trim_text};
use crate::display::Scene;
use crate::layout::page::PageLayout;
use crate::layout::tree::Kind;
use crate::model::{Frame, Trust, Value};
use crate::session::Session;
use crate::values::Result;
use std::collections::HashMap;

const MIN_VALUE: u16 = 31;
const MAX_VALUE: u16 = 32;
const UNCLIPPED_FRAME: u16 = 222;
const ON_TEXT_ACTION: u16 = 263;
const VERTICAL: u16 = 188;
const LINE_WIDTH: u16 = 119;
const LINEAR: u16 = 169;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum ToldRole {
    #[default]
    Group,
    Button,
    CheckBox,
    RadioButton,
    Text,
    Link,
    Image,
    Slider,
    Progress,
    Meter,
    Field,
    RadioGroup = 14,
    Row,
    MenuItem,
    TabGroup,
    Toggle = 19,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Told {
    pub instance: u32,
    pub part: u32,
    pub role: ToldRole,
    pub frame: Frame,
    pub label: String,
    pub value: String,
    pub help: String,
    pub link: Option<String>,
    pub media: Option<String>,
    pub is_enabled: bool,
    pub on: Option<bool>,
    pub is_selected: Option<bool>,
    pub range: Option<[f64; 3]>,
    pub allowed: Allowed,
    pub actions: Vec<String>,
}

pub(crate) trait ToldPlaces {
    fn frame(&self, instance: u32, part: Option<Frame>) -> Option<(Frame, Option<Frame>)>;
    fn is_interactive(&self, instance: u32) -> bool;
}

pub(crate) struct Teller<'a, 'd, P> {
    pub session: &'a Session<'d>,
    pub layout: &'a PageLayout,
    pub scene: Option<&'a Scene>,
    pub places: P,
    pub host: &'a dyn super::AccessHost,
}

impl<P: ToldPlaces> Teller<'_, '_, P> {
    pub fn tell(&self, nodes: &[AccessNode]) -> Result<Option<Vec<Told>>> {
        let mut rows = Vec::with_capacity(nodes.len());
        for node in nodes {
            if !self.tell_node(node, &mut rows)? {
                return Ok(None);
            }
        }
        name_by_headings(&mut rows);
        Ok(Some(rows))
    }

    fn value(&self, instance: u32, key: u16) -> Result<Value> {
        let found = last(properties(self.session, instance)?, key).filter(|property| property.action.is_none());
        Ok(found.map_or(Value::Null, |property| property.value))
    }

    fn number(&self, instance: u32, key: u16) -> Result<Option<f64>> {
        Ok(self.session.values().double(self.value(instance, key)?).filter(|number| number.is_finite()))
    }

    fn truth(&self, instance: u32, key: u16) -> Result<bool> {
        self.session.values().truth(self.value(instance, key)?)
    }

    fn is_trusted(&self) -> bool {
        self.session.trust() == Trust::App
    }

    fn insets_layer(&self, instance: u32, kind: Kind) -> Result<bool> {
        Ok(match kind {
            Kind::Divider | Kind::Image | Kind::Spinner | Kind::Svg | Kind::Media | Kind::Segments | Kind::Toggle | Kind::Progress | Kind::ColorPicker => true,
            Kind::Slider => {
                let is_linear = self.value(instance, LINE_WIDTH)? != Value::Null && self.value(instance, LINEAR)? != Value::Null;
                !self.truth(instance, VERTICAL)? && !is_linear
            }
            _ => false,
        })
    }

    fn layer(&self, node: &AccessNode, kind: Kind) -> Result<Option<Frame>> {
        if !self.insets_layer(node.instance, kind)? {
            return Ok(None);
        }
        Ok(Some(self.inner(node)))
    }

    fn inner(&self, node: &AccessNode) -> Frame {
        let (frame, padding) = (self.layout.layout.tree.n(node.element).frame, self.layout.insets(node.element));
        let (width, height) = ((frame.width - padding.horizontal()).max(0.), (frame.height - padding.vertical()).max(0.));
        Frame { x: padding.leading, y: padding.top, width, height }
    }

    fn frame(&self, node: &AccessNode, kind: Kind) -> Result<Frame> {
        self.part_frame(node.instance, self.layer(node, kind)?)
    }

    fn part_frame(&self, instance: u32, part: Option<Frame>) -> Result<Frame> {
        let is_whole = self.is_trusted() && self.truth(instance, UNCLIPPED_FRAME)?;
        let Some((frame, Some(visible))) = self.places.frame(instance, part) else { return Ok(Frame::default()) };
        Ok(if is_whole { frame } else { visible })
    }

    fn segment_frame(&self, instance: u32, segment: Frame) -> Frame {
        let Some((frame, visible)) = self.places.frame(instance, Some(segment)) else { return Frame::default() };
        if self.is_trusted() { frame } else { visible.unwrap_or_default() }
    }

    fn role(&self, node: &AccessNode, kind: Kind) -> Result<Option<ToldRole>> {
        let named = self.session.values().text(self.value(node.instance, key::ROLE)?)?;
        if Role::named(&named).is_none() {
            match kind {
                Kind::Toggle => return Ok(Some(ToldRole::Toggle)),
                Kind::Image if acts(self.session, node.instance, key::ON_TAP)? && !self.has_checkmark(node.instance)? => {
                    return Ok(Some(ToldRole::Button));
                }
                Kind::Text if node.role == Role::Group => return Ok(Some(ToldRole::Text)),
                _ => {}
            }
        }
        Ok(Some(match node.role {
            Role::Button => ToldRole::Button,
            Role::CheckBox => ToldRole::CheckBox,
            Role::RadioButton => ToldRole::RadioButton,
            Role::Toggle => ToldRole::Toggle,
            Role::StaticText => ToldRole::Text,
            Role::Link => ToldRole::Link,
            Role::Image => ToldRole::Image,
            Role::Slider => ToldRole::Slider,
            Role::LevelIndicator => ToldRole::Meter,
            Role::ProgressIndicator => ToldRole::Progress,
            Role::Group => ToldRole::Group,
            Role::Row => ToldRole::Row,
            Role::MenuItem => ToldRole::MenuItem,
            Role::TabGroup => ToldRole::TabGroup,
            Role::RadioGroup => ToldRole::RadioGroup,
            Role::TextField if matches!(kind, Kind::KeyEntry | Kind::TokenField) => ToldRole::Field,
            Role::TextField | Role::ScrollBar | Role::CodeField | Role::TimePicker | Role::Tokens => return Ok(None),
        }))
    }

    fn has_checkmark(&self, instance: u32) -> Result<bool> {
        let Value::String(name) = self.value(instance, key::CHECKMARK)? else { return Ok(false) };
        Ok(!self.session.values().string(name)?.is_empty())
    }

    fn is_blank(&self, node: &AccessNode) -> Result<bool> {
        let text = styled(self.session, self.layout, node.instance, |text, _, _| Ok(text))?;
        Ok(trim_text(text).is_empty())
    }

    fn range(&self, node: &AccessNode, kind: Kind) -> Result<Option<[f64; 3]>> {
        if kind == Kind::StepSlider {
            let last_step = items(self.session.values(), self.value(node.instance, key::STEPS)?)?.len().saturating_sub(1) as f64;
            let props = properties(self.session, node.instance)?;
            let held = props.iter().rev().find(|p| matches!(p.key, key::VALUE | key::BINDING) && p.action.is_none());
            let value = held.and_then(|p| self.session.values().double(p.value)).filter(|value| value.is_finite());
            return Ok(Some([value.unwrap_or(0.).round().clamp(0., last_step), 0., last_step]));
        }
        let Some(number) = node.number else { return Ok(None) };
        let ends = if kind == Kind::Slider { [self.number(node.instance, MIN_VALUE)?, self.number(node.instance, MAX_VALUE)?] } else { [None; 2] };
        Ok(Some([number, ends[0].unwrap_or(0.), ends[1].unwrap_or(1.)]))
    }

    fn tell_node(&self, node: &AccessNode, rows: &mut Vec<Told>) -> Result<bool> {
        let instance = node.instance;
        let Some(kind) = Kind::from_code(self.session.instances()[instance as usize].kind) else { return Ok(false) };
        if kind == Kind::Segments {
            self.tell_segments(node, rows)?;
            return Ok(true);
        }
        if kind == Kind::TokenField && node.role == Role::Tokens {
            return self.tell_tokens(node, rows);
        }
        if kind == Kind::Media && node.role == Role::Group
            && self.value(instance, key::LABEL)? == Value::Null && self.value(instance, key::ROLE)? == Value::Null
        {
            let mut name = self.session.values().text(self.value(instance, key::IMAGE)?)?;
            if name.is_empty() {
                name = self.session.values().text(self.value(instance, key::TEXT)?)?;
            }
            if !name.is_empty() {
                rows.push(Told {
                    instance,
                    media: Some(name),
                    frame: self.frame(node, kind)?,
                    is_enabled: !waits(self.session, instance)?,
                    ..Told::default()
                });
            }
            return Ok(true);
        }
        let Some(role) = self.role(node, kind)? else { return Ok(false) };
        if kind == Kind::Text {
            let is_plain = Role::named(&self.session.values().text(self.value(instance, key::ROLE)?)?).is_none();
            if acts(self.session, instance, ON_TEXT_ACTION)? || node.link.is_none() && !text_links(self.session, self.layout, node)?.is_empty() {
                return Ok(false);
            }
            if is_plain && !matches!(role, ToldRole::Button | ToldRole::Slider) && self.is_blank(node)? {
                return Ok(true);
            }
        }
        let selected = self.value(instance, key::SELECTED)?;
        let frame = if kind == Kind::TokenField && node.role == Role::TextField {
            let Some(frames) = self.layout.token_frames(self.session, instance) else { return Ok(false) };
            self.token_part_frame(instance, frames.input)?
        } else {
            self.frame(node, kind)?
        };
        let mut row = Told {
            instance,
            role,
            frame,
            label: node.label.clone(),
            value: node.value.clone().unwrap_or_default(),
            help: node.help.clone(),
            link: node.link.clone(),
            is_enabled: node.enabled,
            on: node.on,
            is_selected: if selected == Value::Null { None } else { Some(self.session.values().truth(selected)?) },
            range: self.range(node, kind)?,
            allowed: allowed(self.session, node)?,
            actions: offered_actions(self.session, self.layout, instance)?.into_iter().map(|action| action.name).collect(),
            ..Told::default()
        };
        if role == ToldRole::Text && !row.value.is_empty() {
            let value = std::mem::take(&mut row.value);
            if row.label.is_empty() {
                row.label = value;
            } else if row.label != value {
                row.label = format!("{}, {value}", row.label);
            }
        }
        if waits(self.session, instance)? {
            self.wait(&mut row, kind);
        }
        if kind == Kind::Text && role == ToldRole::Text && self.is_trusted() && row.link.is_none() {
            self.tell_hosted_links(node, row, rows)?;
        } else {
            rows.push(row);
        }
        Ok(true)
    }

    fn tell_hosted_links(&self, node: &AccessNode, mut row: Told, rows: &mut Vec<Told>) -> Result<()> {
        let instance = node.instance;
        let values = self.session.values();
        let spans = items(values, self.value(instance, key::SPANS)?)?;
        if let [span] = spans && let Some(Value::String(host)) = super::named(values, *span, "host")? && !values.string(host)?.is_empty() {
            let links = self.host.hosted_links(self.session, instance, self.inner(node));
            if !links.is_empty() {
                let allowed = Allowed::for_item(self.session, instance, node.focused, true)?;
                if let [(label, target, _)] = links.as_slice()
                    && !acts(self.session, instance, key::ON_TAP)?
                    && let Some(Value::String(text)) = super::named(values, *span, "text")?
                    && super::is_whole_link(values.string(text)?, label)
                {
                    row.role = ToldRole::Link;
                    row.link = Some(target.clone());
                    row.allowed = allowed;
                } else {
                    let is_enabled = row.is_enabled;
                    rows.push(row);
                    for (index, (label, target, frame)) in links.into_iter().enumerate() {
                        rows.push(Told {
                            instance,
                            part: index as u32 + 1,
                            role: ToldRole::Link,
                            frame: self.part_frame(instance, Some(frame))?,
                            label,
                            link: Some(target),
                            is_enabled,
                            allowed: allowed.only(&[Allowed::PRESS, Allowed::REVEAL]),
                            ..Told::default()
                        });
                    }
                    return Ok(());
                }
            }
        }
        rows.push(row);
        Ok(())
    }

    fn wait(&self, row: &mut Told, kind: Kind) {
        row.is_enabled = false;
        row.allowed = Allowed::default();
        row.actions.clear();
        let tells = row.range.is_none() || kind == Kind::StepSlider || row.part == 0 && !row.value.is_empty();
        if row.on.is_none() && tells && self.places.is_interactive(row.instance) {
            let loading = word(self.session, "Loading");
            row.value = if row.value.is_empty() { loading } else { format!("{}, {loading}", row.value) };
        }
    }

    fn tell_segments(&self, node: &AccessNode, rows: &mut Vec<Told>) -> Result<()> {
        let instance = node.instance;
        let split = segments(self.session, self.layout, self.scene, node)?;
        let is_waiting = waits(self.session, instance)?;
        let given = self.session.values().text(self.value(instance, key::LABEL)?)?;
        let blank = Told {
            instance,
            help: self.session.values().text(self.value(instance, key::HELP)?)?,
            is_enabled: !self.truth(instance, key::DISABLED)?,
            ..Told::default()
        };
        if !given.is_empty() {
            let picked = split.items.iter().find(|segment| segment.is_selected);
            let mut group = Told {
                part: split.items.len() as u32,
                role: ToldRole::RadioGroup,
                frame: self.frame(node, Kind::Segments)?,
                label: given,
                value: picked.map_or_else(String::new, |segment| segment.title.clone()),
                allowed: Allowed::REVEAL,
                ..blank.clone()
            };
            if is_waiting {
                self.wait(&mut group, Kind::Segments);
            }
            rows.push(group);
        }
        for (part, segment) in (0..).zip(split.items) {
            let mut button = Told {
                part,
                role: ToldRole::RadioButton,
                frame: segment.frame.map(|frame| self.segment_frame(instance, frame)).unwrap_or_default(),
                label: segment.title,
                on: Some(segment.is_selected),
                allowed: split.allowed,
                ..blank.clone()
            };
            if is_waiting {
                self.wait(&mut button, Kind::Segments);
            }
            rows.push(button);
        }
        Ok(())
    }

    fn token_part_frame(&self, instance: u32, part: Frame) -> Result<Frame> {
        if part.width <= 0. || part.height <= 0. {
            return Ok(Frame::default());
        }
        self.part_frame(instance, Some(part))
    }

    fn tell_tokens(&self, node: &AccessNode, rows: &mut Vec<Told>) -> Result<bool> {
        let instance = node.instance;
        let Some(frames) = self.layout.token_frames(self.session, instance) else { return Ok(false) };
        let split = super::tokens::tokens(self.session, self.layout, node)?;
        let keys = crate::controls::token_input::token_keys(self.session, instance)?;
        let is_waiting = waits(self.session, instance)?;
        for ((token, key), frame) in split.items.into_iter().zip(keys).zip(frames.tokens) {
            let mut row = Told {
                instance,
                part: key.part,
                role: ToldRole::Button,
                frame: self.token_part_frame(instance, frame)?,
                label: token.title,
                is_enabled: node.enabled,
                is_selected: Some(token.is_selected),
                allowed: split.allowed,
                ..Told::default()
            };
            if is_waiting {
                self.wait(&mut row, Kind::TokenField);
            }
            rows.push(row);
        }
        Ok(true)
    }
}

fn name_by_headings(rows: &mut [Told]) {
    let is_control = |row: &Told| !matches!(row.role, ToldRole::Text | ToldRole::Link | ToldRole::Group) && row.part == 0;
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for row in rows.iter().filter(|row| is_control(row) && !row.label.is_empty()) {
        *uses.entry(&row.label).or_default() += 1;
    }
    let mut named = Vec::new();
    for (index, pair) in rows.windows(2).enumerate() {
        let [heading, row] = pair else { continue };
        let is_repeated = is_control(row) && uses.get(row.label.as_str()).is_some_and(|&count| count > 1);
        if is_repeated && heading.role == ToldRole::Text && !heading.label.is_empty() {
            let title = &heading.label;
            let title = if *title == title.to_uppercase() { loom_strings::capitalized(title) } else { title.as_str().into() };
            named.push((index + 1, format!("{title}, {}", row.label)));
        }
    }
    for (index, label) in named {
        rows[index].label = label;
    }
}
