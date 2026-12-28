use super::{
    Error, Snapshot, TextRequest, desktop_steps, packed,
    resources::{Paragraphs, ShapedText},
};
use loom_render::{
    Frame,
    list::TextLine,
    page_images::PageImages,
    page_text::{RTL, TextBackground, TextOutput, tokens},
    runtime::DisplayLayer,
    search_field::SearchField,
    search_icon::SearchIcon,
    text::Value,
    token_field::{Chip, Colors, Layer, TokenField, View},
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Fields {
    session: u64,
    identities: Vec<u64>,
    previous: HashMap<u64, TokenField>,
    labels: crate::desktop::text::batch::Retained,
    pub time: f64,
    pub generation: u64,
    pub moving: bool,
}

impl Fields {
    pub fn begin(&mut self, session: u64, layers: &mut Vec<(u32, Layer)>) {
        self.previous.clear();
        if self.session == session {
            self.previous.extend(
                self.identities
                    .drain(..)
                    .zip(layers.drain(..).map(|(_, layer)| layer.field)),
            );
        } else {
            self.identities.clear();
            layers.clear();
            self.session = session;
        }
    }

    pub fn advance(&mut self, layers: &mut [(u32, Layer)], prepared: bool) {
        if !self.moving && !prepared {
            return;
        }
        let mut retain = prepared;
        self.moving = false;
        for (_, layer) in layers.iter_mut() {
            layer.view.time = self.time;
            retain |= layer.field.advance(self.time);
            self.moving |= layer.field.moving();
        }
        if retain {
            self.previous.clear();
            self.labels
                .replace(layers.iter().flat_map(|(_, layer)| layer.field.blocks()));
        }
        if !prepared {
            self.generation = self.generation.wrapping_add(1);
        }
    }
}

pub(super) fn prepare(
    fields: &mut Fields,
    layers: &mut Vec<(u32, Layer)>,
    snapshot: &Snapshot<'_, '_>,
    layer: &DisplayLayer,
    request: &mut TextRequest<'_>,
    output: &mut TextOutput<'_>,
    blocks: &mut Vec<ShapedText>,
    paragraphs: &mut Paragraphs,
    resolve: impl FnOnce(&mut PageImages) -> Result<(), Error>,
) -> Result<(), Error> {
    let value = |key| {
        request
            .properties
            .iter()
            .rev()
            .find(|p| p.key == key && p.action.is_none())
            .map_or(Value::Null, |p| p.value)
    };
    let items = tokens::read(request.values, value(65)).map_err(|_| Error::Index)?;
    let desktop = cfg!(any(target_os = "linux", target_os = "windows"));
    if items.len() == 0 && !desktop {
        return Ok(());
    }
    let tree = &snapshot.layout.layout.tree;
    let rtl = tree.n(layer.element).has(RTL);
    let padding = tree.style(layer.element).padding;
    let width = (layer.frame.width - padding.horizontal()).max(0.);
    let room = (width - 10. - tokens::CHROME).max(0.);
    let mut labels = Vec::with_capacity(items.len());
    let mut widths = Vec::with_capacity(items.len());
    let mut line = desktop_steps::lines(blocks, paragraphs);
    for item in items {
        let item = item.map_err(|_| Error::Index)?;
        let raw = request.values.text(item.title).map_err(|_| Error::Index)?;
        let title = tokens::title(&raw);
        let label = line(
            if title.is_empty() { "\u{200b}" } else { &title },
            14.,
            400.,
            Some(room),
        )?;
        widths.push(label.width + tokens::CHROME);
        labels.push((item.id, label));
    }
    let flow = tokens::flow(&widths, width, false);
    let overflow = (flow.height + padding.vertical() - layer.frame.height).max(0.);
    let scroll = tree
        .scroll(layer.element)
        .map_or(0., |s| s.offset.y.clamp(0., overflow));
    let left = layer.frame.x + padding.leading;
    let top = layer.frame.y + padding.top - scroll;
    let theme = &snapshot.layout.theme;
    let accent = packed(theme.token("accent"), 1.);
    let red = packed(theme.token("red"), 1.);
    let chosen = theme.resolve_color("accentSelect").unwrap_or_else(|| {
        let [r, g, b, a] = theme.token("accent");
        [r * 0.85, g * 0.85, b * 0.85, a]
    });
    let [r, g, b, a] = theme.token("red");
    let chosen_red = [tokens::Ink::lighter(r), tokens::Ink::lighter(g), tokens::Ink::lighter(b), a];
    let text = packed(theme.token("accentText"), 1.);
    let tint = packed(theme.token("accentText"), 0.7);
    let failed = tokens::failed_ids(request.values, value(66))
        .map_err(|_| Error::Index)?
        .collect::<std::collections::HashSet<_>>();
    let icons = if labels.is_empty() && !fields.previous.contains_key(&request.identity.0) {
        Vec::new()
    } else {
        let clear = SearchField::icon(request, "icon.searchClear", 13., Some(tint), text);
        PageImages::resolve_inline(vec![clear], resolve)?
    };
    let icon = icons.first().and_then(Option::as_ref);
    if !labels.is_empty() {
        let input = tokens::input(flow.end, width, top, rtl);
        request.inner = Frame {
            x: left + input.x,
            ..input
        };
    }
    if desktop {
        let mut parts = HashMap::<i64, u32>::new();
        let chips: Vec<_> = labels
            .into_iter()
            .zip(widths)
            .zip(flow.origins)
            .map(|(((id, label), w), point)| {
                let part = parts.entry(id).or_default();
                *part += 1;
                Chip {
                    id,
                    part: *part,
                    frame: Frame {
                        x: if rtl { width - point.x - w } else { point.x },
                        y: point.y,
                        width: w,
                        height: 22.,
                    },
                    block: label.block,
                    label: [
                        if rtl { w - label.width - 9. } else { 9. },
                        ((22. - (label.height + (label.height * 0.12).floor())) / 2.).round() + label.ascent,
                    ],
                    clear: if rtl { 8. } else { w - 21. },
                    failed: failed.contains(&id),
                }
            })
            .collect();
        let mut field = fields
            .previous
            .remove(&request.identity.0)
            .unwrap_or_default();
        let reduced = snapshot.layout.is_still();
        field.update(&chips, width, fields.time, reduced);
        fields.identities.push(request.identity.0);
        layers.push((
            layer.instance,
            Layer {
                field,
                view: View {
                    origin: [left, top],
                    bounds: layer.frame,
                    time: fields.time,
                    reduced,
                    colors: Colors {
                        accent,
                        selected: packed(chosen, 1.),
                        red,
                        selected_red: packed(chosen_red, 1.),
                        text,
                        clear: tint,
                        ..Default::default()
                    },
                    selected: snapshot.layout.chosen_token(layer.instance).map(|token| (token.id, token.part)),
                },
                editor: request.inner,
                icon: icons.into_iter().next().flatten(),
            },
        ));
        return Ok(());
    }
    let placed = |x: f64, w: f64| left + if rtl { width - x - w } else { x };
    for (((id, label), w), point) in labels.into_iter().zip(widths).zip(flow.origins) {
        let y = top + point.y;
        if y + 22. <= layer.frame.y || y >= layer.frame.y + layer.frame.height {
            continue;
        }
        let frame = Frame {
            x: placed(point.x, w),
            y,
            width: w,
            height: 22.,
        };
        output.background(TextBackground {
            frame,
            radius: 11.,
            color: if failed.contains(&id) { red } else { accent },
            covers_text: false,
            block: None,
        })?;
        output.line(TextLine {
            block: label.block,
            line: 0,
            x: placed(point.x + 9., label.width) as f32,
            baseline: (y + ((22. - (label.height + (label.height * 0.12).floor())) / 2.).round() + label.ascent) as f32,
            scale: 1.,
            opacity: 1.,
            tint: Some(text),
        })?;
        let clear = Frame {
            x: placed(point.x + w - 21., 13.),
            y: y + 4.5,
            width: 13.,
            height: 13.,
        };
        SearchIcon::Clear.place(icon, clear, tint, output)?;
    }
    Ok(())
}
