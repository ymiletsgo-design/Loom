use super::{PageHandle, find, frame::Writer, host, input::integer, number, row_ways};
use loom_runtime::{controls::Point, layout::tree::Kind, session::Input};

fn hosted_editor(kind: u8) -> bool {
    Kind::from_code(kind).is_some_and(Kind::is_input)
}

pub(super) fn query(id: u64, request: &[Input<'_>]) -> Option<Vec<u8>> {
    let handle = find::<PageHandle>(id)?;
    let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| answer(&handle, request)));
    answered.unwrap_or_else(|_| { handle.clear_poison(); None })
}

fn answer(handle: &PageHandle, request: &[Input<'_>]) -> Option<Vec<u8>> {
    let mut guard = handle.try_lock().ok()?;
    let live = guard.as_mut()?;
    let page = &mut live.page;
    let mut w = Writer(Vec::new());
    match *request {
        [Input::Text("revision")] => w.u64(page.snapshot().ok()?.revision)?,
        [Input::Text("loadMore")] => {
            for id in page.host_load_more().ok()? {
                w.string(&id)?;
            }
        }
        [Input::Text("native"), Input::List(kinds), ..] => {
            let mut wanted = [false; 256];
            for &kind in kinds {
                let Input::Int(k) = kind else { return None };
                *wanted.get_mut(usize::try_from(k).ok()?)? = true;
            }
            let snapshot = page.snapshot().ok()?;
            let protected = match &request[2..] {
                [] => &[][..],
                [Input::List(nodes)] => *nodes,
                _ => return None,
            };
            let instances = snapshot.session.instances();
            let field = !protected.is_empty() && instances.iter().any(|i| {
                i.kind == loom_runtime::layout::tree::Kind::TextField as u8 &&
                    protected.iter().any(|n| matches!(n, Input::Int(node) if *node == i64::from(i.node.0)))
            });
            let mut state = 0;
            for (at, _) in instances.iter().enumerate().filter(|(_, i)| wanted[usize::from(i.kind)]) {
                if super::media_slots::skip(&snapshot, at) { continue }
                if !super::media_slots::is_slot(&snapshot, at) { state = 1; break }
                state = 3;
            }
            w.byte(if field { 2 } else { state })?;
        }
        [Input::Text("mediaSlots")] => super::media_slots::write(page, &mut w)?,
        [Input::Text("visiblePlayback"), Input::List(players), x, y, width, height, Input::Int(owner), distance] => {
            let viewport = loom_motion::Rect::new(number(x)?, number(y)?, number(width)?, number(height)?);
            let slide = super::Slide { instance: u32::try_from(owner).ok()?, distance: number(distance)? };
            super::media_slots::visible_playback(page, players, viewport, slide.scroll(), &mut w)?;
        }
        [Input::Text("mediaInside"), target] => {
            let at = match target {
                Input::Text(name) => page.named_instance(name)?,
                Input::List([Input::Int(node), Input::Int(ordinal)]) => resolve(page, *node, *ordinal)?,
                _ => return None,
            };
            let snapshot = page.snapshot().ok()?;
            let layout = snapshot.layout;
            let root = layout.element(at as usize)?;
            let slots = snapshot.session.instances().iter().enumerate().filter(|(i, item)| {
                item.kind == Kind::Media as u8 && layout.element(*i).is_some_and(|e| e == root || layout.is_inside(e, root))
            });
            for (_, item) in slots { w.u64(item.identity.0)?; }
        }
        [Input::Text("platformNodes"), Input::Bool(pins)] => {
            let session = page.snapshot().ok()?.session;
            let all = session.instances();
            let mut keep = vec![false; all.len()];
            let mut lists = false;
            let mut drops = false;
            for (at, item) in all.iter().enumerate() {
                if item.kind == 30 && item.properties.slice(session.properties())?.iter().any(|p| p.key == 192 && session.values().truth(p.value).unwrap_or(true)) { return None }
                drops |= item.properties.slice(session.properties())?.iter().any(|p| matches!(p.key, 184 | 185) && p.action.is_some());
                let lazy = item.kind == 16 && session.lazy_rows(item.identity).is_some();
                if !lazy && !matches!(item.kind, 12 | 30) { continue }
                lists |= lazy;
                let mut parent = Some(at);
                while let Some(index) = parent {
                    if keep[index] { break }
                    let ancestor = all.get(index)?;
                    if ancestor.row_index.is_some() { return None }
                    keep[index] = true;
                    parent = ancestor.parent.map(|p| p as usize);
                }
            }
            if !lists && !pins { return None }
            *keep.first_mut()? = true;
            w.byte(drops.into())?;
            w.count(keep.iter().filter(|&&kept| kept).count())?;
            let mut nodes = std::collections::HashSet::new();
            for (_, item) in all.iter().enumerate().filter(|(at, _)| keep[*at]) {
                if !nodes.insert(item.node) { return None }
                w.u32(item.node.0)?;
                w.u32(item.parent.map_or(u32::MAX, |parent| all[parent as usize].node.0))?;
                let mut props = item.properties.slice(session.properties())?.iter().filter(|p| {
                    matches!(item.kind, 12 | 30 | 13 | 33) && p.action.is_none() && p.binding.is_none()
                });
                w.count(props.clone().count())?;
                for p in &mut props {
                    w.put(&p.key.to_le_bytes())?;
                    w.value(session.values(), p.value, 0)?;
                }
            }
        }
        [Input::Text("tabStop"), Input::Bool(forward), from] => {
            let current = match from {
                Input::Null => None,
                Input::Int(identity) => instance(page, identity),
                Input::List([Input::Int(node), Input::Int(name)]) => Some(resolve(page, *node, *name)?),
                _ => return None,
            };
            if let Some(next) = page.tab_stop(current, forward).ok()? {
                let items = page.snapshot().ok()?.session.instances();
                let item = items.get(next as usize)?;
                w.u64(u64::from(item.node.0) << 32 | u64::from(crate::mac_display::name(items, next as usize)))?;
                w.u32(next)?;
                w.u64(item.identity.0)?;
                for (scroll, delta) in page.tab_reveal(next).ok()? {
                    w.u32(scroll)?;
                    w.floats(&[delta])?;
                }
            } else {
                w.u64(u64::MAX)?;
            }
        }
        [Input::Text("tabRing"), Input::Int(identity)] => {
            if let Some(at) = instance(page, identity).filter(|&at| page.tab_visible(at)) {
                w.u32(at)?;
                if let Some(ring) = page.tab_ring(at) {
                    w.floats(&[ring.frame.x, ring.frame.y, ring.frame.width, ring.frame.height, ring.radius])?;
                }
            } else {
                w.u32(u32::MAX)?;
            }
        }
        [Input::Text("fieldOrder")] => {
            for item in page.snapshot().ok()?.session.instances() {
                if hosted_editor(item.kind) {
                    w.put(&item.identity.0.to_le_bytes())?;
                }
            }
        }
        [Input::Text("field"), Input::Int(instance)] => {
            let at = u32::try_from(instance).ok()?;
            let session = page.snapshot().ok()?.session;
            let item = session.instances().get(at as usize)?;
            if !hosted_editor(item.kind) && !matches!(Kind::from_code(item.kind), Some(Kind::Scroll | Kind::HScroll)) {
                return None;
            }
            let locals = session.instance_locals(at)?;
            w.u32(item.node.0)?;
            w.count(locals.len())?;
            for &value in locals {
                w.value(session.values(), value, 0)?;
            }
        }
        [Input::Text("swipes")] => {
            let rows = page.swiped_rows();
            let held = page.held_swipe();
            let calls = std::mem::take(&mut live.swipe_calls);
            super::swipes::write(&mut w, page.snapshot().ok()?.session, rows, held, calls)?;
        }
        [Input::Text("keys")] => super::swipes::write_keys(&mut w, std::mem::take(&mut live.key_calls))?,
        [Input::Text("tokenCalls")] => super::swipes::write_tokens(&mut w, std::mem::take(&mut live.token_calls))?,
        [Input::Text("tokenHeld")] => w.byte(page.holds_token().into())?,
        [Input::Text("tokenFocus")] => w.byte(page.token_has_focus().into())?,
        [Input::Text("rows"), Input::Int(node)] => {
            super::swipes::rows(&mut w, page.snapshot().ok()?.session, node)?;
        }
        [Input::Text("foreground"), x, y] => {
            w.byte(page.foreground_hit(Point { x: number(x)?, y: number(y)? }).ok()?.into())?;
        }
        [Input::Text("dropShield"), x, y, width, height] => {
            let area = loom_runtime::model::Frame { x: number(x)?, y: number(y)?, width: number(width)?, height: number(height)? };
            if let Some(shield) = page.drop_shield(area).ok()? {
                w.byte(shield.kinds.bits())?;
                w.floats(&[shield.area.x, shield.area.y, shield.area.width, shield.area.height])?;
            }
        }
        [Input::Text("textureSource"), Input::Text(name), Input::Text(consumer)] => {
            let layout = page.snapshot().ok()?.layout;
            let element = |id| layout.element(page.named_instance(id)? as usize);
            let reader = if consumer.is_empty() { u32::MAX } else { element(consumer)? };
            let source = layout.texture_source(reader, name)?;
            w.byte(u8::from(source != element(name)? || !layout.layout.tree.is_live(source)))?;
        }
        [Input::Text("surface"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let snapshot = page.snapshot().ok()?;
            let layout = snapshot.layout;
            let session = snapshot.session;
            let items = session.instances();
            let item = items.get(at as usize)?;
            if layout.texture_source(u32::MAX, name)? != layout.element(at as usize)? { return None; }
            let row = std::iter::successors(Some(item), |i| i.parent.and_then(|p| items.get(p as usize))).find(|i| {
                Kind::from_code(i.kind) == Some(Kind::Group) && i.parent.and_then(|p| items.get(p as usize)).is_some_and(|parent| {
                    Kind::from_code(parent.kind) == Some(Kind::ForEach) &&
                        parent.properties.slice(session.properties()).is_some_and(|props| props.iter().any(|p| p.key == 114 && p.action.is_some()))
                })
            }).map(|i| i.identity);
            w.put(&item.identity.0.to_le_bytes())?;
            let f = page.inspected_frame(at).ok()?;
            let clip = page.anchor(at, None).ok()??;
            w.floats(&[f.x, f.y, f.width, f.height, clip.x, clip.y, clip.width, clip.height])?;
            w.byte(row.is_some_and(|id| page.is_movable_row_for_identity(id).unwrap_or(false)).into())?;
        }
        [Input::Text("namedParts"), Input::Text(name)] => {
            let snapshot = page.snapshot().ok()?;
            let layout = snapshot.layout;
            let tree = &layout.layout.tree;
            let mut pending = vec![layout.element(page.named_instance(name)? as usize)?];
            while let Some(element) = pending.pop() {
                if !tree.is_live(element) || tree.style(element).has(loom_runtime::layout::style::flag::HIDDEN) { continue; }
                let id = layout.id(snapshot.session, element);
                if !id.is_empty() { w.string(&id)?; }
                pending.extend_from_slice(tree.children(element));
            }
        }
        [Input::Text("namedLayer"), Input::Text(name)] => {
            let at = page.named_instance(name)? as usize;
            let items = page.snapshot().ok()?.session.instances();
            let item = items.get(at)?;
            w.put(&item.identity.0.to_le_bytes())?;
            w.u32(item.node.0)?;
            w.u32(crate::mac_display::name(items, at))?;
        }
        [Input::Text("pinEntries")] => {
            let session = page.snapshot().ok()?.session;
            let pins = session.instances().iter().enumerate().filter_map(|(at, instance)| {
                let props = instance.properties.slice(session.properties())?;
                let spec = props.iter().rev().find(|p| p.key == 292 && p.action.is_none())?.value;
                (spec != loom_runtime::model::Value::Null).then_some((at as u32, spec))
            }).collect::<Vec<_>>();
            w.count(pins.len())?;
            for (at, spec) in pins {
                let f = page.original_pin_frame(at).ok()?;
                let session = page.snapshot().ok()?.session;
                let instance = session.instances().get(at as usize)?;
                instance.parent?;
                w.put(&instance.identity.0.to_le_bytes())?;
                w.u32(instance.node.0)?;
                w.u32(crate::mac_display::name(session.instances(), at as usize))?;
                w.floats(&[f.x, f.y, f.width, f.height])?;
                w.value(session.values(), spec, 0)?;
            }
        }
        [Input::Text("positionPins"), Input::List(entries)] => {
            let pins = entries.iter().map(|&entry| {
                let Input::List(&[Input::Int(id), shift]) = entry else { return None };
                Some((loom_runtime::identity::InstanceId(id as u64), number(shift)?))
            }).collect::<Option<std::collections::HashMap<_,_>>>()?;
            page.position_pins(pins).ok()?;
            w.byte(1)?;
        }
        [Input::Text("slideRows"), Input::List(slides)] => {
            let (mut ways, mut moves) = (Vec::with_capacity(slides.len()), Vec::with_capacity(slides.len()));
            for &slide in slides {
                let Input::List(&[way, offset, fades, height, start, seconds, Input::Text(curve)]) = slide else { return None };
                ways.push(way);
                moves.push(loom_runtime::display::RowSlide {
                    offset: match offset {
                        Input::Null => None,
                        Input::List(&[x, y]) => Some([number(x)?, number(y)?]),
                        _ => return None,
                    },
                    fades: integer::<u8>(fades)? != 0,
                    height: match height {
                        Input::Null => None,
                        height => Some(number(height)?),
                    },
                    start: number(start)?,
                    curve: loom_motion::Curve::named(curve, number(seconds)?, 0.),
                });
            }
            let rows = row_ways::rows(page, &ways)?;
            page.slide_rows(rows.into_iter().zip(moves).filter_map(|(row, slide)| Some((row?, slide))));
            w.byte(1)?;
        }
        [Input::Text("watchRow"), way] => {
            let id = row_ways::rows(page, &[way])?.pop()??;
            page.watch_leaving_row(id);
            w.put(&id.0.to_le_bytes())?;
        }
        [Input::Text("fadeRow"), Input::Int(id), x, y, start, seconds] => {
            let id = loom_runtime::identity::InstanceId(id as u64);
            page.fade_leaving_row(id, [number(x)?, number(y)?], number(start)?, number(seconds)?);
            w.byte(1)?;
        }
        [Input::Text("dropRows"), Input::List(ids)] => {
            let ids = ids.iter().map(|&id| match id {
                Input::Int(id) => Some(loom_runtime::identity::InstanceId(id as u64)),
                _ => None,
            }).collect::<Option<Vec<_>>>()?;
            page.drop_leaving_rows(ids);
            w.byte(1)?;
        }
        [Input::Text("captureMoves"), slot, field, Input::List(keys)] => {
            live.moves.capture(page, slot, field, keys, &mut w)?;
        }
        [Input::Text("presentMoves"), Input::Bool(throughout)] => {
            live.moves.present(page, throughout, &mut w)?;
        }
        [Input::Text("fieldAt"), Input::Int(kind), x, y] => {
            let point = Point { x: number(x)?, y: number(y)? };
            w.put(&page.field_at(u8::try_from(kind).ok()?, point).ok()??.to_le_bytes())?;
        }
        [Input::Text(kind @ ("hitIDs" | "hitRows")), x, y, ref rest @ ..] => {
            let transforms = hit_poses(page, rest)?;
            let hits = page.transformed_hits_at(Point { x: number(x)?, y: number(y)? }, &transforms).ok()?;
            let snapshot = page.snapshot().ok()?;
            for hit in hits {
                let at = hit.instance as usize;
                if kind == "hitRows" {
                    let item = snapshot.session.instances().get(at)?;
                    w.put(&item.identity.0.to_le_bytes())?;
                    w.floats(&[hit.point.x, hit.point.y])?;
                } else {
                    let name = snapshot.layout.id(snapshot.session, snapshot.layout.element(at)?);
                    if !name.is_empty() { w.string(&name)?; }
                }
            }
        }
        [Input::Text(kind @ ("hitDrag" | "hitStrip" | "hitPager" | "hitPress" | "hitPressOrTap")), x, y] => {
            let hit = page.hit_target(Point { x: number(x)?, y: number(y)? }, |_, target| match kind {
                "hitDrag" => target.on_drag.is_some(),
                "hitPager" => target.scroll_policy.pager,
                "hitStrip" => !target.scroll_policy.pager && target.scroll.is_some_and(|s| s.horizontal && s.furthest > 1.),
                _ => !target.control.disabled && (target.on_press.is_some() || kind == "hitPressOrTap" && target.control.tap),
            }).ok()?;
            if kind == "hitPager" {
                w.u32(hit?.instance)?;
            } else if matches!(kind, "hitDrag" | "hitStrip") {
                w.byte(hit.is_some().into())?;
            } else {
                let at = hit?.instance;
                let session = page.snapshot().ok()?.session;
                w.u32(crate::mac_display::name(session.instances(), at as usize))?;
                host::append_element(session, at, &mut w.0)?;
            }
        }
        [Input::Text("control"), x, y] => {
            let point = Point { x: number(x)?, y: number(y)? };
            w.byte(page.control_hit(point).ok()?.is_some().into())?;
        }
        [Input::Text("takesClick"), x, y] => {
            w.byte(page.takes_click(Point { x: number(x)?, y: number(y)? }, false).ok()?.into())?;
        }
        [Input::Text(kind @ ("tap" | "menu" | "menuText")), x, y] => {
            let point = Point { x: number(x)?, y: number(y)? };
            let hit = match kind {
                "tap" => page.control_hit(point),
                _ => page.context_hit(point, kind == "menuText"),
            }.ok()??;
            write_hit(page, hit, &mut w, false)?;
        }
        [Input::Text(what @ ("inlineAction" | "concealed")), x, y] => {
            let point = Point { x: number(x)?, y: number(y)? };
            let (_, hit) = live.pointer_target(point, false, false)?;
            let hit = hit?;
            if what == "concealed" {
                (hit.press == Some(super::TextPress::Hidden)).then_some(())?;
                w.byte(1)?;
            } else {
                let action = hit.action()?;
                let rect = action.frame;
                w.count(action.index)?;
                w.floats(&[rect.x, rect.y, rect.width, rect.height])?;
                let frame = live.page.control_frame(hit.instance).ok()?;
                write_lent_target(&live.page, hit.instance, frame, false, &mut w)?;
            }
        }
        [Input::Text(name @ ("contextMenu" | "pageMenu")), x, y, Input::Bool(text_menu)] => {
            let point = Point { x: number(x)?, y: number(y)? };
            if name == "pageMenu" && live.pointer_target(point, false, false)?.1.as_ref().is_some_and(|h| h.action().is_some()) {
                return Some(vec![3]);
            }
            let page = &mut live.page;
            match page.context_menu(point, text_menu).ok()? {
                loom_runtime::page::ContextMenu::None => w.byte(0)?,
                loom_runtime::page::ContextMenu::Fallback => w.byte(1)?,
                loom_runtime::page::ContextMenu::Hit(hit) => {
                    w.byte(2)?;
                    write_hit(page, hit, &mut w, true)?;
                }
            }
        }
        [Input::Text("segmentSelection"), Input::Text(id)] => {
            let at = page.named_instance(id)? as usize;
            let snapshot = page.snapshot().ok()?;
            let name = snapshot.session.instances().get(at)?.identity;
            let (index, pill, moving) = snapshot.display.drawing()?.strip_selection(name)?;
            w.count(index.map_or(0, |i| i + 1))?;
            w.byte(moving.into())?;
            if let Some(frame) = pill {
                w.floats(&[frame.x, frame.y, frame.width, frame.height])?;
            }
        }
        [Input::Text("segmentSlots"), Input::Text(id)] => {
            write_segments(page, page.named_instance(id)?, &mut w)?;
        }
        [Input::Text("segmentSlots"), Input::Int(node), Input::Int(name)] => {
            let at = resolve(page, node, name)?;
            write_segments(page, at, &mut w)?;
        }
        [Input::Text("offscreen"), width] => {
            let width = number(width)?;
            let snapshot = page.snapshot().ok()?;
            let was = std::mem::take(&mut live.metrics.missing);
            let result = super::offscreen::inspect(snapshot.session, &mut live.metrics, width, &mut w);
            let missing = std::mem::replace(&mut live.metrics.missing, was);
            if missing { return None; }
            result?;
        }
        [Input::Text("measure"), width, ref rest @ ..] if rest.len() <= 1 => {
            let limit = |n: f64| if n < 0. || !n.is_finite() { f64::INFINITY } else { n };
            let proposal = super::Size {
                width: limit(number(width)?),
                height: match rest.first() {
                    Some(value) => limit(number(*value)?),
                    None => f64::INFINITY,
                },
            };
            let was = std::mem::take(&mut live.metrics.missing);
            let result = page.measure_root(&mut live.metrics, proposal);
            let missing = std::mem::replace(&mut live.metrics.missing, was);
            let size = result.ok()?;
            if missing || !size.width.is_finite() || !size.height.is_finite() { return None; }
            w.floats(&[size.width, size.height])?;
        }
        [Input::Text("cursor"), x, y, Input::Bool(buttons), Input::Bool(hidden), action,
            Input::Bool(link), Input::Bool(field), Input::Bool(selectable)] => {
            let action = match action {
                Input::Text(s) => Some(s),
                Input::Null => None,
                _ => return None,
            };
            let shape = loom_runtime::controls::hover::over_text(hidden, || action, || link, field, || selectable);
            let point = Point { x: number(x)?, y: number(y)? };
            w.string(match shape {
                Some(name) => name,
                None => page.cursor_at(point, buttons).ok()??,
            })?;
        }
        [Input::Text(kind @ ("textTarget" | "selectableTarget" | "markupTarget")), ref args @ ..] => {
            let (at, point) = match args {
                [x, y, rest @ ..] => {
                    let poses = hit_poses(page, rest)?;
                    let point = Point { x: number(*x)?, y: number(*y)? };
                    let hit = page.transformed_text_hit(point, &poses, |session, at, target| match kind {
                        "selectableTarget" => target.selectable,
                        "markupTarget" => session.instances()[at as usize].properties.slice(session.properties()).is_some_and(|props| {
                            use loom_runtime::model::Value;
                            const MARKDOWN: u16 = 67;
                            const SPANS: u16 = 125;
                            let last = |key| props.iter().rev().find(|p| p.key == key && p.action.is_none()).map_or(Value::Null, |p| p.value);
                            !matches!(last(SPANS), Value::Null) || match last(MARKDOWN) {
                                Value::Null | Value::Bool(false) => false,
                                Value::String(id) => session.values().string(id).is_ok_and(|mode| !mode.is_empty()),
                                _ => true,
                            }
                        }),
                        _ => true,
                    }).ok()??;
                    (hit.instance, Some(hit.point))
                }
                [Input::Int(identity)] => (instance(page, *identity)?, None),
                _ => return None,
            };
            let origin = page.control_frame(at).ok()?;
            let snapshot = page.snapshot().ok()?;
            let mut frame = snapshot.layout.text_spot(snapshot.session, at, point.unwrap_or_default()).ok()??.inner;
            if let Some(local) = point { w.floats(&[local.x - frame.x, local.y - frame.y])?; }
            frame.x += origin.x;
            frame.y += origin.y;
            write_lent_target(page, at, frame, false, &mut w)?;
        }
        [Input::Text("text"), x, y] => {
            let point = Point { x: number(x)?, y: number(y)? };
            let hit = page.text_hit(point).ok()??;
            let snapshot = page.snapshot().ok()?;
            let item = snapshot.session.instances().get(hit.instance as usize)?;
            w.u32(item.node.0)?;
            w.floats(&[hit.point.x, hit.point.y])?;
        }
        [Input::Text("textLeaf"), Input::Int(node), Input::Text(id), Input::Int(row)] => {
            let at = if id.is_empty() {
                resolve(page, node, row.wrapping_add(1).wrapping_shl(12))?
            } else {
                page.named_instance(id)?
            };
            let snapshot = page.snapshot().ok()?;
            let item = snapshot.session.instances().get(at as usize)?;
            if i64::from(item.node.0) != node || Kind::from_code(item.kind) != Some(Kind::Text) {
                return None;
            }
            let element = snapshot.layout.element(at as usize)?;
            let mut bytes = Vec::new();
            host::element_into(&snapshot, at, &mut bytes)?;
            w.floats(&[snapshot.layout.text_frame_in_page(element).width])?;
            w.put(&bytes)?;
        }
        [Input::Text("inputTarget"), Input::Int(index), Input::Int(identity)] => {
            let at = u32::try_from(index).ok()?;
            let session = page.snapshot().ok()?.session;
            if session.instances().get(at as usize)?.identity.0 != identity as u64 {
                return None;
            }
            write_target(session, at, &mut w)?;
        }
        [Input::Text("popoverAnchor"), Input::Text(id), scroll, distance] => {
            let slide = super::interaction::slide(scroll, distance)?.map(|(instance, distance)| loom_runtime::page::Scroll { instance, distance });
            let f = page.slid_popover_anchor(id, slide).ok()??;
            w.floats(&[f.x, f.y, f.width, f.height])?;
        }
        [Input::Text("hoverMoves"), x, y, scroll, distance] => {
            let point = Point { x: number(x)?, y: number(y)? };
            w.byte(page.hover_moves(point, super::interaction::slide(scroll, distance)?).ok()?.into())?;
        }
        [Input::Text("tooltips"), x, y, width, height, scroll, distance] => {
            let clip = loom_runtime::model::Frame { x: number(x)?, y: number(y)?, width: number(width)?, height: number(height)? };
            let slide = match scroll {
                Input::Null => None,
                Input::Int(index) => Some((u32::try_from(index).ok()?, number(distance)?)),
                _ => return None,
            };
            let regions = page.slid_tooltip_regions(clip, slide).ok()?;
            w.count(regions.len())?;
            for region in regions {
                let f = region.rect;
                w.floats(&[f.x, f.y, f.width, f.height])?;
                w.string(&region.text)?;
            }
        }
        [Input::Text("heldRow"), Input::Int(instance), slide] => {
            let snapshot = page.snapshot().ok()?;
            let scroll = snapshot.layout.element(usize::try_from(instance).ok()?)?;
            let (id, index, y) = snapshot.layout.held_row_in_view(scroll, number(slide)?)?;
            let index = u32::try_from(index).ok()?;
            w.floats(&[y])?;
            let end = index.checked_add(1)?;
            page.with_session(|session| session.with_row_keys(id, index..end, |values, keys| {
                w.value(values, *keys.first()?, 0)
            })).ok()??;
        }
        [Input::Text("holdRow"), Input::Int(instance), key, offset, Input::Bool(once)] => {
            page.hold_row(Some(u32::try_from(instance).ok()?), Some(key), number(offset)?, once).ok()?;
            w.byte(1)?;
        }
        [Input::Text("releaseRow"), Input::Int(instance)] => {
            let scroll = if instance == -1 { None } else { Some(u32::try_from(instance).ok()?) };
            page.hold_row(scroll, None, 0., false).ok()?;
            w.byte(1)?;
        }
        [Input::Text("inspect"), Input::Int(skip), Input::Int(limit), Input::Bool(details), ref rest @ ..] => {
            let root = match rest {
                [] => None,
                [Input::Text(name)] => Some(page.named_instance(name)?),
                _ => return None,
            };
            inspect(page, root, usize::try_from(skip).ok()?, usize::try_from(limit).ok()?.min(256), details, &mut w)?;
        }
        [Input::Text("renderedRows")] => {
            let snapshot = page.snapshot().ok()?;
            let session = snapshot.session;
            let items = session.instances();
            let tree = &snapshot.layout.layout.tree;
            let mut rows = Vec::new();
            let mut pending = Vec::new();
            for (at, item) in items.iter().enumerate() {
                let (Some(key), Some(index), Some(parent)) = (item.row_key, item.row_index, item.parent) else { continue };
                let list = snapshot.layout.element(parent as usize)?;
                if !tree.is_lazy(list) || !tree.is_live(list) { continue; }
                pending.clear();
                pending.push(snapshot.layout.element(at)?);
                while let Some(content) = pending.pop() {
                    if !tree.is_live(content) { continue; }
                    if tree.n(content).kind.transparent() {
                        pending.extend(tree.children(content).iter().rev().copied());
                    } else {
                        rows.push((snapshot.layout.instance(content)?, items.get(parent as usize)?.node.0, index, key));
                        break;
                    }
                }
            }
            for (at, node, index, key) in rows {
                let Ok(f) = page.inspected_frame(at) else { continue };
                w.u32(node)?;
                w.u32(index)?;
                w.value(page.snapshot().ok()?.session.values(), key, 0)?;
                w.floats(&[f.x, f.y, f.width, f.height])?;
            }
        }
        [Input::Text("slidePosition"), Input::Int(instance)] => {
            let (position, from, to, curve) = page.slide_motion(u32::try_from(instance).ok()?)?;
            w.floats(&[position])?;
            if let loom_motion::CurveKind::Spring { mass, stiffness, damping, .. } = curve.kind {
                w.floats(&[from, to, curve.duration, mass, stiffness, damping])?;
            }
        }
        [Input::Text("pinRows"), Input::Int(instance)] => {
            let snapshot = page.snapshot().ok()?;
            let scroll = snapshot.layout.element(usize::try_from(instance).ok()?)?;
            let (list, origin, rows) = snapshot.layout.pin_rows(scroll)?;
            w.floats(&[origin])?;
            w.count(rows.offsets.len())?;
            let end = rows.offsets.len().try_into().ok()?;
            let estimate = rows.resolved_estimate();
            for (&offset, &height) in rows.offsets.iter().zip(&rows.heights) {
                w.floats(&[offset, loom_runtime::layout::rows::known(height, estimate)])?;
            }
            page.with_session(|session| session.with_row_keys(list, 0..end, |values, keys| {
                keys.iter().try_for_each(|&key| w.value(values, key, 0))
            })).ok()??;
        }
        [Input::Text("rows"), Input::Int(instance), slide] => {
            let snapshot = page.snapshot().ok()?;
            let scroll = snapshot.layout.element(usize::try_from(instance).ok()?)?;
            let (node, range) = snapshot.layout.visible_rows(scroll, number(slide)?)?;
            w.u32(node)?;
            w.count(range.start)?;
            w.count(range.end)?;
        }
        [Input::Text("contains"), Input::Text(name), Input::Bool(pending)] => {
            w.byte(page.snapshot().ok()?.session.may_have_element(name, pending).ok()?.into())?;
        }
        [Input::Text("built"), Input::Text(name)] => {
            w.byte(page.snapshot().ok()?.session.has_built_element(name).ok()?.into())?;
        }
        [Input::Text("findReveal"), Input::Int(node), Input::Int(name), scale, Input::List(rects), ref rest @ ..] => {
            let local = match rest {
                [] => false,
                [Input::Bool(flag)] => *flag,
                _ => return None,
            };
            let snapshot = page.snapshot().ok()?;
            let items = snapshot.session.instances();
            let at = items.iter().enumerate().position(|(i, item)| {
                i64::from(item.node.0) == node && i64::from(crate::mac_display::name(items, i)) == name
            })?;
            let origin = if local {
                snapshot.layout.text_frame_in_page(snapshot.layout.element(at)?)
            } else {
                loom_runtime::model::Frame::default()
            };
            let frame = |value| {
                let [x, y, width, height] = *super::list(value)? else { return None; };
                let rect = loom_runtime::model::Frame { x: number(x)? + origin.x, y: number(y)? + origin.y, width: number(width)?, height: number(height)? };
                (rect.width >= 0. && rect.height > 0. && (rect.x + rect.width).is_finite() && (rect.y + rect.height).is_finite()).then_some(rect)
            };
            let (head, rest) = rects.split_first()?;
            let first = frame(*head)?;
            let mut span = first;
            for &row in rest {
                let r = frame(row)?;
                let right = (span.x + span.width).max(r.x + r.width);
                let bottom = (span.y + span.height).max(r.y + r.height);
                span.x = span.x.min(r.x);
                span.y = span.y.min(r.y);
                span.width = right - span.x;
                span.height = bottom - span.y;
            }
            for (at, across, target) in snapshot.layout.reveal_text(at, first, span, number(scale)?)? {
                w.u32(at)?;
                w.byte(u8::from(across))?;
                w.floats(&[target])?;
            }
        }
        [Input::Text("findScope"), Input::Int(node)] => {
            let snapshot = page.snapshot().ok()?;
            let (_, id, width) = search_list(&snapshot, u32::try_from(node).ok()?)?;
            w.u32(snapshot.session.lazy_rows(id)?.0)?;
            w.floats(&[width])?;
            w.u64(snapshot.session.row_facts_revision(id).ok()?)?;
            w.u64(id.0)?;
        }
        [Input::Text("findRow"), Input::Int(node), Input::Int(index)] => {
            let snapshot = page.snapshot().ok()?;
            let (list, id, width) = search_list(&snapshot, u32::try_from(node).ok()?)?;
            let index = u32::try_from(index).ok()?;
            if let Some((at, _)) = snapshot.session.instances().iter().enumerate().find(|(_, i)| i.parent == Some(list) && i.row_index == Some(index)) {
                search_row(&mut w, snapshot.session, snapshot.layout, at)?;
            } else {
                let mut host = RowMeasure(live.metrics.hosted.as_mut()?);
                page.with_session(|session| session.with_search_row(id, index, |row| {
                    let mut layout = loom_runtime::layout::page::PageLayout::default();
                    layout.layout(row, &mut host, super::Size { width, height: 32768. })?;
                    Ok(search_row(&mut w, row, &layout, 1))
                })).ok()??;
            }
        }
        [Input::Text("findRowTarget"), Input::Int(node), Input::Int(index)] => {
            let snapshot = page.snapshot().ok()?;
            let (mut at, id, _) = search_list(&snapshot, u32::try_from(node).ok()?)?;
            loop {
                let item = snapshot.session.instances().get(at as usize)?;
                if item.kind == loom_runtime::layout::tree::Kind::Scroll as u8 {
                    let scroll = snapshot.layout.element(at as usize)?;
                    let (list, origin, rows) = snapshot.layout.pin_rows(scroll)?;
                    if list != id { return None; }
                    let height = snapshot.layout.layout.tree.n(scroll).frame.height;
                    w.u32(at)?;
                    w.floats(&[origin + rows.offsets.get(usize::try_from(index).ok()?)? - height / 2.])?;
                    break;
                }
                at = item.parent?;
            }
        }
        [Input::Text("findLeaves")] => {
            use loom_runtime::layout::{style::flag, tree::Kind};
            let snapshot = page.snapshot().ok()?;
            let session = snapshot.session;
            let tree = &snapshot.layout.layout.tree;
            let instances = session.instances();
            let mut ancestors = Vec::with_capacity(instances.len());
            let mut bytes = Vec::new();
            let mut count = 0u32;
            let mut missing = false;
            w.byte(0)?;
            w.u32(0)?;
            for (at, item) in instances.iter().enumerate() {
                let (parent, scroll) = match item.parent {
                    Some(i) => *ancestors.get(i as usize)?,
                    None => (true, u32::MAX),
                };
                let element = snapshot.layout.element(at)?;
                let chosen = tree.n(element).kind.transparent()
                    || tree.host(element).is_none_or(|pe| tree.n(pe).kind != Kind::Fits || tree.chosen(pe) == element);
                let visible = parent && chosen && tree.is_live(element) && !tree.style(element).has(flag::HIDDEN)
                    && !item.properties.slice(session.properties())?.iter().any(|p| {
                        p.key == 22 && session.values().double(p.value).is_some_and(|opacity| opacity <= 0.)
                    });
                let kind = Kind::from_code(item.kind);
                ancestors.push((visible, if matches!(kind, Some(Kind::Scroll | Kind::HScroll)) { at as u32 } else { scroll }));
                if !visible {
                    continue;
                }
                if tree.is_lazy(element) && tree.children(element).len() < tree.rows(element).count() {
                    missing = true;
                }
                if kind != Some(Kind::Text) || item.properties.slice(session.properties())?.iter().any(|p| {
                    p.key == 244 && !matches!(p.value, loom_runtime::model::Value::Null)
                }) {
                    continue;
                }
                if count >= 65536 {
                    missing = true;
                    break;
                }
                host::element_into(&snapshot, at as u32, &mut bytes)?;
                let (clip_state, content, clip) = snapshot.layout.text_document_clip(element);
                w.u32(item.node.0)?;
                w.u32(crate::mac_display::name(instances, at))?;
                w.u32(scroll)?;
                w.count(bytes.len())?;
                w.put(&bytes)?;
                w.byte(u8::from(snapshot.layout.is_uncovered(element)))?;
                w.byte(clip_state)?;
                w.floats(&[content.width, content.height, clip.x, clip.y, clip.width, clip.height])?;
                count += 1;
            }
            w.0[0] = u8::from(missing);
            w.0[1..5].copy_from_slice(&count.to_le_bytes());
        }
        [Input::Text("keepPage"), instance, index] => {
            page.keep_page(integer(instance)?, integer(index)?)?;
            w.byte(1)?;
        }
        [Input::Text("pagerLayout"), instance] => {
            use loom_runtime::layout::tree::bit;
            let snapshot = page.snapshot().ok()?;
            let layout = &snapshot.layout.layout;
            let tree = &layout.tree;
            let e = snapshot.layout.element(integer(instance)?)?;
            if !tree.is_pager(e) || !tree.n(e).has(bit::LAID) { return None; }
            let pages = tree.n(e).laid;
            let state = tree.scroll(e)?;
            w.count(layout.measure_count)?;
            w.byte(direction(tree.n(e)))?;
            w.count(pages.len())?;
            w.count((state.pager_shown + 1) as usize)?;
            w.count((state.pager_keep + 1) as usize)?;
            let frame = tree.n(e).frame;
            w.floats(&[frame.x, frame.y, frame.width, frame.height])?;
            for i in 0..pages.len() {
                let child = tree.id(pages, i);
                let node = tree.n(child);
                let attached = i as i32 == state.pager_shown || i as i32 == state.pager_keep;
                let pending = !node.has(bit::MEASURED) || node.has(bit::PENDING | bit::DEFERRED | bit::HELD)
                    || tree.held.iter().any(|&held| snapshot.layout.is_inside(held, child));
                w.byte(direction(node) | (u8::from(attached) << 2) | (u8::from(pending) << 3))?;
                let f = node.frame;
                w.floats(&[f.x, f.y, f.width, f.height, node.proposal.width, node.proposal.height])?;
            }
        }
        [Input::Text(mode @ ("openingFrames" | "hostFrames"))] => {
            use loom_runtime::layout::tree::bit;
            let snapshot = page.snapshot().ok()?;
            let tree = &snapshot.layout.layout.tree;
            let host = mode == "hostFrames";
            let mut rows = std::collections::HashMap::<u32, Vec<u32>>::new();
            let instances = snapshot.session.instances();
            if host {
                for item in instances {
                    if let (Some(parent), Some(index)) = (item.parent, item.row_index) {
                        rows.entry(parent).or_default().push(index);
                    }
                }
            }
            let mut lazy = None;
            for (at, item) in instances.iter().enumerate() {
                if let Some(list) = lazy {
                    if item.parent.is_some_and(|parent| parent >= list) {
                        use loom_runtime::layout::tree::Kind;
                        let kind = Kind::from_code(item.kind)?;
                        if kind.is_input() || matches!(kind, Kind::Scene3D | Kind::Media) {
                            return None;
                        }
                        continue;
                    }
                    lazy = None;
                }
                let element = snapshot.layout.element(at)?;
                if !tree.is_live(element) {
                    return None;
                }
                let node = tree.n(element);
                let list = tree.is_lazy(element);
                if list && !host { lazy = Some(at as u32); }
                let scroll = tree.scroll(element).filter(|_| host && matches!(node.kind, Kind::Scroll | Kind::HScroll));
                w.u32(item.node.0)?;
                w.byte(item.kind)?;
                w.byte(u8::from(node.has(bit::RTL)) | u8::from(node.has(bit::MIRRORED)) << 1
                    | u8::from(scroll.is_some()) << 2 | u8::from(host && list) << 3)?;
                w.u32(u32::from(node.choice))?;
                let f = node.frame;
                w.floats(&[f.x, f.y, f.width, f.height])?;
                if let Some(s) = scroll {
                    w.floats(&[s.content.width, s.content.height, s.offset.x, s.offset.y, s.lead])?;
                }
                if host && list {
                    let (visible, pin) = snapshot.layout.row_window(element, snapshot.viewport);
                    let (index, dy) = pin.unwrap_or((u32::MAX, 0.));
                    w.u32(visible.start)?;
                    w.u32(visible.end)?;
                    w.u32(index)?;
                    w.floats(&[dy])?;
                    let realized = rows.get(&(at as u32)).map_or(&[][..], Vec::as_slice);
                    w.count(realized.len())?;
                    for index in realized { w.u32(*index)?; }
                }
            }
        }
        [Input::Text("rowFrames"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let snapshot = page.snapshot().ok()?;
            let tree = &snapshot.layout.layout.tree;
            let mut open: Vec<(u32, usize)> = Vec::new();
            for (index, item) in snapshot.session.instances().iter().enumerate().skip(at as usize) {
                if index as u32 != at && item.parent.is_none_or(|parent| parent < at) {
                    break;
                }
                while open.last().is_some_and(|(above, _)| item.parent != Some(*above)) {
                    close_record(&mut w.0, open.pop()?.1)?;
                }
                open.push((index as u32, w.0.len()));
                w.u32(0)?;
                let node = snapshot.layout.element(index).filter(|element| tree.is_live(*element)).map(|element| tree.n(element));
                write_page_frame(item, node, false, &mut w)?;
            }
            while let Some((_, start)) = open.pop() {
                close_record(&mut w.0, start)?;
            }
        }
        [Input::Text("frame"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let f = page.control_frame(at).ok()?;
            w.floats(&[f.x, f.y, f.width, f.height])?;
        }
        [Input::Text("rect"), Input::Int(node), Input::Int(ordinal)] => {
            let at = resolve(page, node, ordinal)?;
            let f = page.inspected_frame(at).ok()?;
            w.floats(&[f.x, f.y, f.width, f.height])?;
        }
        [Input::Text("rect"), Input::Text(name), Input::Bool(skip_hidden)] => {
            let at = page.named_instance(name)?;
            if skip_hidden {
                let snapshot = page.snapshot().ok()?;
                let element = snapshot.layout.element(at as usize)?;
                if snapshot.layout.layout.tree.style(element).has(loom_runtime::layout::style::flag::HIDDEN) {
                    return None;
                }
            }
            let f = page.inspected_frame(at).ok()?;
            w.floats(&[f.x, f.y, f.width, f.height])?;
        }
        [Input::Text("style"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let snapshot = page.snapshot().ok()?;
            host::append_element(snapshot.session, at, &mut w.0)?;
        }
        [Input::Text("keyframes"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let session = page.snapshot().ok()?.session;
            let item = session.instances().get(at as usize)?;
            let props = item.properties.slice(session.properties())?;
            let frames = props.iter().rev().find(|p| p.key == host::KEYFRAMES_KEY)?;
            w.value(session.values(), frames.value, 0)?;
        }
        [Input::Text("lentRow"), Input::Text(name)] => {
            let at = page.named_instance(name)?;
            let frame = page.inspected_frame(at).ok()?;
            write_lent_target(page, at, frame, true, &mut w)?;
        }
        [Input::Text("lentRow"), Input::Int(node), Input::Int(name)] => {
            let at = resolve(page, node, name)?;
            write_lent_row(page, at, &mut w)?;
        }
        [Input::Text("lentRow"), Input::Int(identity)] => {
            let at = instance(page, identity)?;
            write_lent_row(page, at, &mut w)?;
        }
        [Input::Text("horizontalSwipe"), x, y] => {
            let (kind, local_x, width) = page.horizontal_swipe(loom_runtime::controls::Point { x: number(x)?, y: number(y)? }).ok()?;
            w.byte(kind)?;
            if kind == 2 { w.floats(&[local_x, width])?; }
        }
        [Input::Text("pagerBlocksSwipeBack")] => {
            w.byte(u8::from(page.pager_blocks_swipe_back().ok()?))?;
        }
        _ => return None,
    }
    Some(w.0)
}

fn inspect(page: &mut loom_runtime::page::Page<'_>, root: Option<u32>, skip: usize, limit: usize, details: bool, w: &mut Writer) -> Option<()> {
    use loom_runtime::layout::style::flag;
    let mut rows = Vec::new();
    {
        let layout = page.snapshot().ok()?.layout;
        let tree = &layout.layout.tree;
        let mut todo = vec![(layout.element(root.unwrap_or(0) as usize)?, 0u32, String::from("@0"), None)];
        let mut seen = 0;
        while let Some((e, depth, path, selected)) = todo.pop() {
            if !tree.is_live(e) || !details && tree.style(e).has(flag::HIDDEN) { continue; }
            let kind = tree.n(e).kind;
            if !kind.transparent() && selected.is_some_and(|chosen| e != chosen) { continue; }
            if seen >= skip {
                let node = tree.n(e);
                let measured = root.is_some() && node.has(loom_runtime::layout::tree::bit::MEASURED);
                rows.push((layout.instance(e)?, depth, path.clone(), direction(node), measured.then_some(node.proposal)));
                if rows.len() > limit { break; }
            }
            seen += 1;
            let chosen = if kind == Kind::Fits { Some(tree.chosen(e)) } else { selected.filter(|_| kind.transparent()) };
            let level = depth + u32::from(!kind.transparent());
            for (i, &child) in tree.children(e).iter().enumerate().rev() {
                todo.push((child, level, format!("{path}.{i}"), chosen));
            }
        }
    }
    w.u32(0)?;
    for (index, (at, depth, path, direction, proposal)) in rows.into_iter().enumerate() {
        if index == limit || w.0.len() >= 512 << 10 {
            w.0[..4].copy_from_slice(&u32::try_from(skip + index).ok()?.to_le_bytes());
            break;
        }
        let f = page.inspected_frame_in(at, root).unwrap_or_default();
        let session = page.snapshot().ok()?.session;
        let item = session.instances().get(at as usize)?;
        let start = w.0.len();
        w.u32(0)?;
        w.u32(depth)?;
        w.string(&path)?;
        w.u32(item.node.0)?;
        w.byte(direction | (u8::from(proposal.is_some()) << 2))?;
        w.floats(&[f.x, f.y, f.width, f.height])?;
        if let Some(size) = proposal {
            w.floats(&[size.width, size.height])?;
        }
        write_target(session, at, w)?;
        close_record(&mut w.0, start)?;
    }
    Some(())
}

fn close_record(out: &mut [u8], start: usize) -> Option<()> {
    let size = u32::try_from(out.len().checked_sub(start + 4)?).ok()?;
    out.get_mut(start..start + 4)?.copy_from_slice(&size.to_le_bytes());
    Some(())
}

pub(super) fn write_hit(page: &mut loom_runtime::page::Page<'_>, hit: loom_runtime::controls::hit::Hit, w: &mut Writer, with_segment: bool) -> Option<()> {
    let at = hit.instance;
    let frame = page.anchor(at, None).ok()??;
    let session = page.snapshot().ok()?.session;
    let item = session.instances().get(at as usize)?;
    w.put(&item.identity.0.to_le_bytes())?;
    w.u32(item.node.0)?;
    w.floats(&[hit.point.x, hit.point.y, frame.x, frame.y, frame.width, frame.height])?;
    if with_segment {
        let segment = if item.kind == loom_runtime::layout::tree::Kind::Segments as u8 {
            page.strip_slot(item.identity, hit.point.x).map_or(-1, |i| i as i64)
        } else { -1 };
        w.put(&segment.to_le_bytes())?;
    }
    write_target(session, at, w)
}

fn write_target(session: &loom_runtime::session::Session<'_>, at: u32, w: &mut Writer) -> Option<()> {
    let locals = session.instance_locals(at)?;
    w.count(locals.len())?;
    for &value in locals { w.value(session.values(), value, 0)?; }
    host::append_element(session, at, &mut w.0)
}

fn direction(node: &loom_runtime::layout::tree::Node) -> u8 {
    use loom_runtime::layout::tree::bit;
    u8::from(node.has(bit::RTL)) | u8::from(node.has(bit::MIRRORED)) << 1
}

fn write_page_frame(
    item: &loom_runtime::session::Instance,
    node: Option<&loom_runtime::layout::tree::Node>,
    disabled: bool,
    w: &mut Writer,
) -> Option<()> {
    w.u32(item.node.0)?;
    w.byte(item.kind)?;
    w.byte(node.map_or(0, direction) | (u8::from(disabled) << 3))?;
    w.u32(node.map_or(0, |n| u32::from(n.choice)))?;
    let f = node.map(|n| n.frame).unwrap_or_default();
    w.floats(&[f.x, f.y, f.width, f.height])
}

fn write_lent_row(page: &mut loom_runtime::page::Page<'_>, at: u32, w: &mut Writer) -> Option<()> {
    let frame = page.control_frame(at).ok()?;
    write_lent_target(page, at, frame, false, w)
}

fn write_lent_target(page: &loom_runtime::page::Page<'_>, at: u32, frame: loom_runtime::model::Frame, with_path: bool, w: &mut Writer) -> Option<()> {
    let snapshot = page.snapshot().ok()?;
    let session = snapshot.session;
    let items = session.instances();
    let item = items.get(at as usize)?;
    let own = snapshot.layout.layout.tree.n(snapshot.layout.element(at as usize)?);
    w.put(&item.identity.0.to_le_bytes())?;
    w.u32(item.node.0)?;
    w.u32(crate::mac_display::name(items, at as usize))?;
    w.byte(direction(own) | (u8::from(with_path) << 2))?;
    w.floats(&[frame.x, frame.y, frame.width, frame.height])?;
    if with_path {
        let start = w.0.len();
        w.u32(0)?;
        let mut current = Some(at);
        while let Some(index) = current {
            let item = items.get(index as usize)?;
            let element = snapshot.layout.element(index as usize)?;
            const DISABLED_KEY: u16 = 58;
            let props = item.properties.slice(session.properties())?;
            let disabled = props.iter().rev().find(|p| p.key == DISABLED_KEY)
                .is_some_and(|p| session.values().truth(p.value).unwrap_or(true));
            write_page_frame(item, Some(snapshot.layout.layout.tree.n(element)), disabled, w)?;
            current = item.parent;
        }
        close_record(&mut w.0, start)?;
    }
    write_target(session, at, w)
}

pub(super) fn instance(page: &loom_runtime::page::Page<'_>, identity: i64) -> Option<u32> {
    page.snapshot().ok()?.session.instances().iter().position(|item| item.identity.0 == identity as u64).map(|at| at as u32)
}

fn hit_poses(page: &loom_runtime::page::Page<'_>, rest: &[Input<'_>]) -> Option<Vec<(u32, [f64; 9])>> {
    let mut poses = Vec::new();
    for pose in rest {
        let Input::List([Input::Int(node), Input::Int(name), matrix @ ..]) = pose else { return None };
        let mut values = [0.; 9];
        if matrix.len() != values.len() { return None; }
        for (dst, &src) in values.iter_mut().zip(matrix) {
            *dst = number(src)?;
            if !dst.is_finite() { return None; }
        }
        if let Some(instance) = resolve(page, *node, *name) { poses.push((instance, values)); }
    }
    Some(poses)
}

fn resolve(page: &loom_runtime::page::Page<'_>, node: i64, name: i64) -> Option<u32> {
    let items = page.snapshot().ok()?.session.instances();
    items.iter().enumerate().position(|(i, item)| {
        i64::from(item.node.0) == node && i64::from(crate::mac_display::name(items, i)) == name
    }).map(|at| at as u32)
}

fn write_segments(page: &mut loom_runtime::page::Page<'_>, at: u32, w: &mut Writer) -> Option<()> {
    let frame = page.control_frame(at).ok()?;
    let identity = page.snapshot().ok()?.session.instances().get(at as usize)?.identity;
    let slots = page.strip_slots(identity)?;
    w.floats(&[frame.x, frame.y, frame.width, frame.height])?;
    w.count(slots.len())?;
    for s in slots { w.floats(&[s.x, s.y, s.width, s.height])?; }
    Some(())
}

#[test]
fn context_hits_keep_the_local_point_and_skip_disabled_rows() {
    let id = super::motion_tests::test_page(r#"state hits = 0
VStack(spacing: 0) {
    Rect().frame(width: 80, height: 40).onMenu { hits += 1 }
    Rect().frame(width: 80, height: 40).onMenu { hits += 1 }.disabled(true)
}"#);
    let hit = |y| query(id, &[Input::Text("menu"), Input::Int(202), Input::Int(y)]);
    let bytes = hit(649).unwrap();
    assert_eq!(f64::from_le_bytes(bytes[12..20].try_into().unwrap()), 32.);
    assert_eq!(f64::from_le_bytes(bytes[20..28].try_into().unwrap()), 9.);
    assert!(hit(692).is_none());
    assert!(crate::free(id));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::motion_tests::test_page;

    #[test]
    fn rows_of_a_short_list_can_be_captured_and_moved() {
        let id = test_page(r#"ScrollView {
            VStack(spacing: 0) {
                for row in ["a", "b", "c"] key row { Rect().frame(width: 40, height: 20).id(row) }
            }
        }.frame(width: 100, height: 200)"#);
        let handle = find::<PageHandle>(id).unwrap();
        {
            let guard = handle.lock().unwrap();
            let snapshot = guard.as_ref().unwrap().page.snapshot().unwrap();
            let rows: Vec<_> = snapshot.session.instances().iter().enumerate().filter_map(|(at, row)| {
                let list = snapshot.layout.element(row.parent? as usize)?;
                Some((list, row.row_index?, snapshot.layout.element(at)?))
            }).collect();
            assert_eq!(rows.len(), 3);
            for (list, index, row) in rows {
                assert!(!snapshot.layout.layout.tree.is_lazy(list) && snapshot.layout.can_follow_row_moves(list));
                let (top, offset, clip) = snapshot.layout.visible_row_place(list, index as usize, row).unwrap();
                assert_eq!((top, offset, clip.height), (f64::from(index) * 20., 0., 1360.));
            }
        }
        assert!(crate::free(id));
    }

    #[test]
    fn popover_anchor_follows_the_visible_slice_during_scroll() {
        let id = test_page(r#"ScrollView {
            VStack(spacing: 0) {
                Rect().frame(width: 20, height: 20).id("target")
                Rect().frame(width: 20, height: 240)
            }
        }.frame(width: 100, height: 80).id("list")"#);
        let handle = find::<PageHandle>(id).unwrap();
        let list = handle.lock().unwrap().as_ref().unwrap().page.named_instance("list").unwrap();
        let anchor = |distance| query(id, &[Input::Text("popoverAnchor"), Input::Text("target"), Input::Int(list as i64), Input::Double(distance)])
            .map(|rect| f64::from_le_bytes(rect[24..].try_into().unwrap()));
        assert_eq!(anchor(0.), Some(20.));
        assert_eq!(anchor(10.), Some(10.));
        assert_eq!(anchor(25.), None);
        assert!(crate::free(id));
    }

    #[test]
    fn glass_press_stops_at_the_nearest_pane_or_the_first_transparent_branch() {
        use loom_runtime::controls::page::GlassPress;
        let nested = r#"ZStack {
            ZStack { Rect().frame(width: 30, height: 30).onTap { } }
                .frame(width: 60, height: 60).glass(interactive: true)
        }.frame(width: 90, height: 90).glass(interactive: true)"#;
        let child = "Rect().frame(width: 30, height: 30).glass(interactive: true, ancestorPress: true)";
        for (source, width) in [
            (nested.to_owned(), Some(60.)),
            (nested.replace("60).glass", "60).disabled(true).glass"), None),
            (format!("ZStack {{ if true {{ {child} }}
{child}.disabled(true) }}.onTap {{ }}"), Some(30.)),
            (format!("ZStack {{ ZStack {{ {child} }} }}.onTap {{ }}"), Some(0.)),
            (format!("ZStack {{ {child} }}.disabled(true).onTap {{ }}"), None),
        ] {
            let id = test_page(&source);
            let handle = find::<PageHandle>(id).unwrap();
            {
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let answer = page.glass_press(Point { x: 210., y: 680. }).unwrap();
                let actual = match answer {
                    GlassPress::Glass(at) => Some(page.control_frame(at).unwrap().width),
                    GlassPress::Outside(_) => Some(0.),
                    GlassPress::Nobody => None,
                };
                assert_eq!(actual, width, "{source}");
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn native_editor_hover_keeps_the_page_cursor_and_platform_press() {
        use loom_runtime::controls::page::PointerRoute;
        let id = test_page(r#"state q = ""
SearchField("Search", text: $q).fillWidth().fillHeight()"#);
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let inside = Point { x: 10., y: 10. };
            assert!(page.pointer_route(inside, false).unwrap() == PointerRoute::Page);
            assert_eq!(page.cursor_at(inside, true).unwrap(), Some("iBeam"));
            assert!(page.pointer_route(inside, true).unwrap() == PointerRoute::Platform);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn page_hover_follows_depth_order_and_source_order_on_ties() {
        use loom_runtime::controls::page::PointerRoute;
        for (z, expected) in [(1, "pointingHand"), (0, "resizeLeftRight")] {
            let id = test_page(&format!(r#"meta hitTestDepthContainer = "root"
ZStack {{
    Rect().fillWidth().fillHeight().cursor("pointingHand").zIndex({z})
    Rect().fillWidth().fillHeight().cursor("resizeLeftRight")
}}.fillWidth().fillHeight().id("root")"#));
            let handle = find::<PageHandle>(id).unwrap();
            {
                let mut guard = handle.lock().unwrap();
                let page = &mut guard.as_mut().unwrap().page;
                let inside = Point { x: 10., y: 10. };
                assert!(page.pointer_route(inside, false).unwrap() == PointerRoute::Page);
                assert_eq!(page.cursor_at(inside, true).unwrap(), Some(expected));
            }
            assert!(crate::free(id));
        }
    }

    #[test]
    fn token_time_and_code_fields_share_the_hosted_editor_order_and_locals() {
        let id = test_page(r#"state q = ""
VStack {
    SearchField("Search", text: $q)
    for label in ["A", "B"] key label { TokenField(label, text: $q, tokens: []).frame(width: 180) }
    TextField("Plain", text: $q)
    TimePicker(time: ["hours": 12, "minutes": 5, "seconds": nil])
    CodeField(count: 5).secretField("auth")
    KeyEntry(text: "a", selection: 1)
}"#);
        let handle = find::<PageHandle>(id).unwrap();
        let mut order = Vec::new();
        let mut tokens = Vec::new();
        {
            let guard = handle.lock().unwrap();
            let session = guard.as_ref().unwrap().page.snapshot().unwrap().session;
            for (index, item) in session.instances().iter().enumerate() {
                if matches!(Kind::from_code(item.kind), Some(Kind::TextField | Kind::SearchField | Kind::TokenField | Kind::TimePicker | Kind::CodeField | Kind::KeyEntry)) {
                    order.extend_from_slice(&item.identity.0.to_le_bytes());
                }
                if item.kind == Kind::TokenField as u8 {
                    tokens.push((index, item.node.0));
                }
            }
        }
        assert_eq!(tokens.len(), 2);
        assert_eq!(query(id, &[Input::Text("fieldOrder")]).unwrap(), order);
        for (index, node) in tokens {
            let field = query(id, &[Input::Text("field"), Input::Int(index as i64)]).unwrap();
            assert_eq!(field[..4], node.to_le_bytes());
            assert_ne!(field[4..8], [0; 4]);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn inspect_page_walks_in_display_order_and_resumes_after_the_limit() {
        let id = test_page(r#"VStack {
            Rect().frame(height: 10).id("first")
            VStack { Rect().frame(height: 12).id("absent") }.hidden(true)
            Rect().frame(height: 14).id("second")
        }.id("top")"#);
        let inspect = |skip, limit, details| query(id, &[Input::Text("inspect"), Input::Int(skip), Input::Int(limit), Input::Bool(details)]).unwrap();
        let first = inspect(0, 2, false);
        let next = i64::from(u32::from_le_bytes(first[..4].try_into().unwrap()));
        let has = |packet: &[u8], text: &str| packet.windows(text.len()).any(|part| part == text.as_bytes());
        assert_eq!(next, 2);
        assert!(has(&first, "top") && has(&first, "first") && !has(&first, "second"));
        let last = inspect(next, 32, false);
        assert_eq!(&last[..4], &[0; 4]);
        assert!(has(&last, "second") && !has(&last, "first") && !has(&last, "absent"));
        assert!(has(&inspect(0, 32, true), "absent"));
        assert!(crate::free(id));
    }

    #[test]
    fn rendered_rows_skip_empty_branches_before_the_first_view() {
        let id = test_page(r#"state showPrefix = false
state items = ["row-1", "row-2"]
ScrollView {
    List(spacing: 0) {
        for item in items key item {
            if showPrefix { Rect().frame(height: 10).fillWidth() }
            HStack { Rect() }.frame(height: 50).fillWidth().id(item)
        }
    }
}.fillWidth().fillHeight()"#);
        let handle = find::<PageHandle>(id).unwrap();
        for dark in [false, true] {
            {
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                let surface = super::super::Surface { dark, viewport: super::super::Size { width: 300., height: 120. }, ..live.surface };
                super::super::perform(live, surface, &[], &[], super::super::Output::Advance).unwrap();
            }
            let rows = query(id, &[Input::Text("renderedRows")]).unwrap();
            for key in ["row-1", "row-2"] {
                let frame = query(id, &[Input::Text("rect"), Input::Text(key), Input::Bool(true)]).unwrap();
                assert!(rows.windows(frame.len()).any(|part| part == frame));
                let layer = query(id, &[Input::Text("namedLayer"), Input::Text(key)]).unwrap();
                let node = u32::from_le_bytes(layer[8..12].try_into().unwrap());
                let ordinal = u32::from_le_bytes(layer[12..16].try_into().unwrap());
                assert_eq!(query(id, &[Input::Text("rect"), Input::Int(node.into()), Input::Int(ordinal.into())]).unwrap(), frame);
            }
        }
        assert!(crate::free(id));
    }

    #[test]
    fn backing_uses_media_identities_only_from_the_requested_branch() {
        let id = test_page(r#"VStack {
            HStack { Media("one").id("inside") }.id("row")
            Media("two").id("outside")
        }"#);
        let named = |key| query(id, &[Input::Text("namedLayer"), Input::Text(key)]).unwrap();
        let slots = |key| query(id, &[Input::Text("mediaInside"), Input::Text(key)]).unwrap();
        assert_eq!(slots("row"), named("inside")[..8]);
        assert_eq!(slots("outside"), named("outside")[..8]);
        let layer = named("inside");
        let address = layer[8..].chunks_exact(4).map(|v| Input::Int(i64::from(u32::from_le_bytes(v.try_into().unwrap())))).collect::<Vec<_>>();
        assert_eq!(query(id, &[Input::Text("mediaInside"), Input::List(&address)]).unwrap(), slots("row"));
        assert!(crate::free(id));
    }

    #[test]
    fn playback_follows_the_containing_row_not_the_media_or_another_row() {
        let id = test_page(r#"VStack(spacing: 0) {
            ZStack { Media("one").frame(width: 10, height: 10).id("a") }.frame(height: 40).id("row")
            ZStack { Media("two").frame(width: 10, height: 10).id("b") }.frame(height: 40).id("row")
        }"#);
        let key = |name| {
            let bytes = query(id, &[Input::Text("namedLayer"), Input::Text(name)]).unwrap();
            i64::from_le_bytes(bytes[..8].try_into().unwrap())
        };
        let (a, b) = (key("a"), key("b"));
        let keys = [Input::List(&[Input::Int(a), Input::Text("row")]), Input::List(&[Input::Int(b), Input::Text("row")])];
        let frame = query(id, &[Input::Text("rect"), Input::Text("a"), Input::Bool(true)]).unwrap();
        let top = f64::from_le_bytes(frame[8..16].try_into().unwrap()) - 15.;
        let visible = |y| query(id, &[Input::Text("visiblePlayback"), Input::List(&keys), Input::Int(0), Input::Double(y), Input::Int(1000), Input::Int(1), Input::Int(0), Input::Int(0)]).unwrap();
        assert_eq!(visible(top + 39.), a.to_le_bytes());
        assert_eq!(visible(top + 40.), b.to_le_bytes());
        assert!(visible(top + 80.).is_empty());
        assert!(crate::free(id));
    }

    #[test]
    fn shader_texture_checks_the_named_layer_and_its_branch() {
        let id = test_page(r#"VStack {
            Rect().frame(width: 8, height: 8).id("art")
            ZStack { Rect().id("hidden") }.hidden(true)
            ZStack { Rect().preventsCapture() }.id("protected")
            ZStack { Rect().id("reader") }.id("around")
        }"#);
        let allowed = |source, consumer| {
            query(id, &[Input::Text("textureSource"), Input::Text(source), Input::Text(consumer)]) == Some(vec![0])
        };
        assert!(allowed("art", "reader"));
        assert!(allowed("art", ""));
        for source in ["missing", "hidden", "protected", "reader", "around"] {
            assert!(!allowed(source, "reader"), "{source}");
        }
        assert!(!allowed("reader", "around"));
        assert!(!allowed("art", "unknown"));
        assert!(crate::free(id));
    }

    #[test]
    fn named_surfaces_follow_clips_and_exclude_hidden_or_protected_layers() {
        let id = test_page(r#"ZStack(alignment: .topLeading) {
            ZStack(alignment: .topLeading) {
                Rect().frame(width: 30, height: 30).background(.accent).offset(x: 20).id("photo")
                Rect().frame(width: 8, height: 8).id("badge")
            }.frame(width: 40, height: 40).clip().id("row")
            ZStack { Rect().id("hidden") }.opacity(0)
            ZStack { Rect().preventsCapture() }.id("private")
        }"#);
        let surface = |name| query(id, &[Input::Text("surface"), Input::Text(name)]);
        let photo = surface("photo").unwrap();
        let layer = query(id, &[Input::Text("namedLayer"), Input::Text("photo")]).unwrap();
        assert_eq!(photo[..8], layer[..8]);
        assert_eq!(f64::from_le_bytes(photo[24..32].try_into().unwrap()), 30.);
        assert_eq!(f64::from_le_bytes(photo[56..64].try_into().unwrap()), 20.);
        for key in ["absent", "hidden", "private"] { assert!(surface(key).is_none(), "{key}"); }
        let names = query(id, &[Input::Text("namedParts"), Input::Text("row")]).unwrap();
        assert!(names.windows(5).any(|part| part == b"badge"));
        assert!(!names.windows(7).any(|part| part == b"private"));
        assert!(crate::free(id));
    }

    #[test]
    fn named_frames_follow_control_and_parent_availability() {
        use loom_runtime::{model::SlotId, session::Event};
        let id = test_page(r#"state locked = true
VStack { Rect().frame(width: 40, height: 30).id("row").disabled(locked) }.disabled(!locked)"#);
        let handle = find::<PageHandle>(id).unwrap();
        for dark in [false, true] {
            for locked in [false, true] {
                {
                    let mut guard = handle.lock().unwrap();
                    let live = guard.as_mut().unwrap();
                    let surface = super::super::Surface { dark, ..live.surface };
                    let change = Event::Set(SlotId(0), Input::Bool(locked));
                    super::super::perform(live, surface, &[change], &[], super::super::Output::Advance).unwrap();
                }
                let row = query(id, &[Input::Text("lentRow"), Input::Text("row")]).unwrap();
                let path = &row[53..];
                assert_eq!(path[5] & 8 != 0, locked);
                assert_eq!(path[42 + 5] & 8 != 0, !locked);
            }
        }
        assert!(crate::free(id));
    }

    #[test]
    fn named_queries_follow_display_geometry_and_visibility() {
        let id = test_page(r#"ZStack {
            Rect().frame(width: 60, height: 20).id("child")
            Rect().frame(width: 10, height: 10).hidden(true).id("hidden")
        }.scale(0.5)"#);
        let handle = find::<PageHandle>(id).unwrap();
        for dark in [false, true] {
            {
                let mut guard = handle.lock().unwrap();
                let live = guard.as_mut().unwrap();
                let surface = super::super::Surface { dark, ..live.surface };
                super::super::perform(live, surface, &[], &[], super::super::Output::Advance).unwrap();
            }
            let rect = |name| query(id, &[Input::Text("rect"), Input::Text(name), Input::Bool(true)]);
            let frame = rect("child").unwrap();
            let lend = |name| query(id, &[Input::Text("lentRow"), Input::Text(name)]);
            let target = lend("child").unwrap();
            assert_eq!(&target[17..49], frame.as_slice());
            assert_eq!(target[16] & 4, 4);
            let path = u32::from_le_bytes(target[49..53].try_into().unwrap());
            assert!(path >= 2 * 42);
            assert_eq!(f64::from_le_bytes(target[79..87].try_into().unwrap()), 60.);
            assert_eq!(f64::from_le_bytes(target[87..95].try_into().unwrap()), 20.);
            assert!(lend("unknown").is_none());
            assert_eq!(f64::from_le_bytes(frame[16..24].try_into().unwrap()), 30.);
            assert_eq!(f64::from_le_bytes(frame[24..32].try_into().unwrap()), 10.);
            assert!(rect("hidden").is_none());
            assert!(rect("absent").is_none());
            assert_eq!(query(id, &[Input::Text("namedLayer"), Input::Text("child")]).unwrap().len(), 16);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn tab_queries_follow_the_swift_focus_recording_until_activation() {
        use crate::page::{Event, Output, Size, SlotId, Surface, perform};

        let recording = include_str!("../../../runtime/tests/fixtures/focus-keys.txt");
        let (document, cases) = recording.split_once("\ncase ").unwrap();
        let mut checked = 0;
        for case in cases.split("\ncase ") {
            let (name, steps) = case.split_once('\n').unwrap();
            let id = host::tests::hosted(document.trim_end(), 0);
            let handle = find::<PageHandle>(id).unwrap();
            let viewport = Size { width: 400., height: 400. };
            let mut surface = Surface { viewport, reduces_motion: true, ..Surface::default() };
            let advance = |surface, events: &[Event<'_>]| {
                let mut guard = handle.lock().unwrap();
                perform(guard.as_mut().unwrap(), surface, events, &[], Output::Advance).unwrap();
            };
            advance(surface, &[]);
            let mut from = Input::Null;
            for line in steps.lines() {
                let (step, expected) = line.split_once(" | ").unwrap();
                surface.now += 1.;
                let mut stop = None;
                match step.split(' ').collect::<Vec<_>>()[..] {
                    ["key", "space" | "return" | "enter"] => break,
                    ["key", key @ ("tab" | "shift+tab")] => {
                        let reply = query(id, &[Input::Text("tabStop"), Input::Bool(key == "tab"), from]).unwrap();
                        assert_eq!(reply.len(), 20, "{name}: {step}");
                        let word = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap());
                        let (node, key) = (word(&reply[4..8]), word(&reply[..4]));
                        let guard = handle.lock().unwrap();
                        let page = &guard.as_ref().unwrap().page;
                        let at = word(&reply[8..12]);
                        assert_eq!(resolve(page, node.into(), key.into()), Some(at), "{name}: {step}");
                        stop = Some(at);
                        from = Input::Int(i64::from_le_bytes(reply[12..20].try_into().unwrap()));
                    }
                    ["width", width] => {
                        surface.viewport.width = width.parse().unwrap();
                        advance(surface, &[]);
                    }
                    ["set", slot, value] => {
                        let index = {
                            let guard = handle.lock().unwrap();
                            let session = guard.as_ref().unwrap().page.snapshot().unwrap().session;
                            session.document().slots.iter().position(|s| session.values().string(s.name) == Ok(slot)).unwrap()
                        };
                        let value = value.parse().map_or_else(|_| Input::Bool(value.parse().unwrap()), Input::Int);
                        advance(surface, &[Event::Set(SlotId(index as u32), value)]);
                    }
                    _ => panic!("{step}"),
                }
                let mut actual = "- | -".to_owned();
                if let Input::Int(_) = from {
                    let reply = query(id, &[Input::Text("tabRing"), from]).unwrap();
                    let at = u32::from_le_bytes(reply[..4].try_into().unwrap());
                    if let Some(stop) = stop { assert_eq!(stop, at, "{name}: {step}"); }
                    if at == u32::MAX {
                        from = Input::Null;
                    } else {
                        assert_eq!(reply.len(), 44, "{name}: {step}");
                        let guard = handle.lock().unwrap();
                        let shown = guard.as_ref().unwrap().page.snapshot().unwrap();
                        let target = shown.layout.id(shown.session, shown.layout.element(at as usize).unwrap());
                        let side = |bytes: &[u8]| format!("{:?}", f64::from_le_bytes(bytes.try_into().unwrap()));
                        let frame = reply[4..36].chunks_exact(8).map(side).collect::<Vec<_>>().join(" ");
                        actual = format!("{target} | {frame}");
                    }
                }
                assert_eq!(actual, expected.strip_suffix(" | -").unwrap(), "{name}: {step}");
                checked += 1;
            }
            assert!(crate::free(id));
        }
        assert_eq!(checked, 151);
    }

    #[test]
    fn a_tab_stop_on_another_page_loses_the_focus_ring() {
        let id = test_page(r#"state p = 1
Pager(selection: $p) {
    VStack { Rect().frame(width: 80, height: 40).onTap {}.id("first") }
    VStack { Rect().frame(width: 80, height: 40).onTap {}.id("second") }
}"#);
        let handle = find::<PageHandle>(id).unwrap();
        for (name, visible) in [("first", false), ("second", true)] {
            let (at, identity) = {
                let guard = handle.lock().unwrap();
                let page = &guard.as_ref().unwrap().page;
                let at = page.named_instance(name).unwrap();
                (at, page.snapshot().unwrap().session.instances()[at as usize].identity.0)
            };
            let reply = query(id, &[Input::Text("tabRing"), Input::Int(identity as i64)]).unwrap();
            assert_eq!(u32::from_le_bytes(reply[..4].try_into().unwrap()), if visible { at } else { u32::MAX });
        }
        assert!(crate::free(id));
    }

    #[test]
    fn keyboard_scroll_follows_the_selected_page_even_when_the_other_list_is_measured() {
        let id = test_page(r#"state p = 1
Pager(selection: $p) {
    ScrollView { Rect().frame(height: 2000) }.id("first")
    ZStack { ScrollView { Rect().frame(height: 2000) }.id("second") }
}"#);
        let handle = find::<PageHandle>(id).unwrap();
        {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let selected = page.named_instance("second");
            assert!(selected.is_some());
            assert_eq!(page.wheel_hit(None, false, false, None).unwrap(), selected);
            assert_eq!(page.wheel_hit(None, true, false, None).unwrap(), None);
        }
        assert!(crate::free(id));
    }

    #[test]
    fn hosted_pager_defers_the_neighbour_until_the_first_drag_step() {
        let doc = super::super::motion_tests::test_document(r#"state selected = 0
Pager(selection: $selected) {
    Rect().id("first")
    ZStack { ScrollView { Rect().frame(height: 800) }.id("inner") }.id("next")
    Rect().id("last")
}.id("pager")"#);
        let id = super::super::host::tests::hosted_document(&doc, 0);
        let handle = find::<PageHandle>(id).unwrap();
        let height = || {
            let mut guard = handle.lock().unwrap();
            let page = &mut guard.as_mut().unwrap().page;
            let at = page.named_instance("inner").unwrap();
            let snapshot = page.snapshot().unwrap();
            snapshot.layout.layout.tree.content(snapshot.layout.element(at as usize).unwrap()).height
        };
        assert_eq!(height(), 0.);
        let instance = handle.lock().unwrap().as_ref().unwrap().page.named_instance("pager").unwrap();
        let selection = || {
            let bytes = query(id, &[Input::Text("pagerLayout"), Input::Int(instance.into())]).unwrap();
            let index = |at: usize| i32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) - 1;
            (index(9), index(13))
        };
        assert_eq!(selection(), (0, -1));
        let keep = |index| query(id, &[Input::Text("keepPage"), Input::Int(instance.into()), Input::Int(index)]);
        assert!(keep(3).is_none());
        assert!(keep(-2).is_none());
        assert_eq!(keep(1), Some(vec![1]));
        let step = |distance| {
            let mut guard = handle.lock().unwrap();
            let live = guard.as_mut().unwrap();
            let scroll = loom_runtime::page::Scroll { instance, distance };
            super::super::perform(live, live.surface, &[], if distance == 0. { &[] } else { std::slice::from_ref(&scroll) }, super::super::Output::Advance).unwrap();
            let snapshot = live.page.snapshot().unwrap();
            let e = snapshot.layout.element(instance as usize).unwrap();
            let tree = &snapshot.layout.layout.tree;
            (tree.offset(e).x, tree.scroll(e).unwrap().pager_keep)
        };
        assert_eq!(step(0.), (0., 1));
        assert_eq!(selection(), (0, 1));
        assert_eq!(height(), 800.);
        assert_eq!(step(90.), (90., 1));
        assert!(crate::free(id));
    }

    #[test]
    fn opening_frames_require_the_editor_to_be_outside_the_virtual_rows() {
        let id = test_page(r#"state query = ""
ScrollView { List { for i in range(100) key i { SearchField("Name", text: $query).frame(height: 32) }.rowHeight(32) } }"#);
        assert!(query(id, &[Input::Text("openingFrames")]).is_none());
        assert!(crate::free(id));
    }

    #[test]
    fn host_frames_keep_scroll_geometry_realized_row_indices_and_following_siblings() {
        let id = test_page("VStack { ScrollView { List { for i in range(200) key i { Rect().frame(height: 30) } } }.frame(height: 90)\nRect().frame(width: 20, height: 10) }");
        let bytes = query(id, &[Input::Text("hostFrames")]).unwrap();
        let mut frame = bytes.as_slice();
        let mut scrolls = 0;
        let mut lists = 0;
        while !frame.is_empty() {
            let flags = frame[5];
            if frame.len() == 42 {
                assert_eq!(frame[4], 17);
                assert_eq!(f64::from_le_bytes(frame[34..42].try_into().unwrap()), 10.);
            }
            frame = &frame[42..];
            if flags & 4 != 0 {
                scrolls += 1;
                assert!(f64::from_le_bytes(frame[8..16].try_into().unwrap()) > 90.);
                frame = &frame[40..];
            }
            if flags & 8 != 0 {
                lists += 1;
                let number = |offset: usize| u32::from_le_bytes(frame[offset..offset + 4].try_into().unwrap());
                assert_eq!(number(0), 0);
                assert_eq!(number(4), 3);
                assert_eq!(number(8), u32::MAX);
                let count = number(20) as usize;
                assert!((3..200).contains(&count));
                for row in 0..count {
                    assert_eq!(number(24 + row * 4), row as u32);
                }
                frame = &frame[24 + count * 4..];
            }
        }
        assert_eq!((scrolls, lists), (1, 1));
        assert!(crate::free(id));
    }

    #[test]
    fn opening_frames_leave_out_lazy_rows_and_keep_following_siblings() {
        let id = test_page("VStack { ScrollView { List { for i in range(200) key i { Rect().frame(height: 30) } } }.frame(height: 90)\nRect().frame(width: 20, height: 10) }");
        let frames = query(id, &[Input::Text("openingFrames")]).unwrap();
        let records = frames.chunks_exact(42);
        assert!(records.remainder().is_empty());
        let kinds = records.map(|row| row[4]).collect::<Vec<_>>();
        assert_eq!(kinds, [0, 12, 13, 16, 17]);
        let tail = &frames[frames.len() - 16..];
        assert_eq!(f64::from_le_bytes(tail[..8].try_into().unwrap()), 20.0);
        assert_eq!(f64::from_le_bytes(tail[8..].try_into().unwrap()), 10.0);
        assert!(crate::free(id));
    }
}

#[test]
fn cursor_uses_text_before_button_and_host_cursor_targets() {
    let id = super::motion_tests::test_page(r#"state hits = 0
Rect().frame(width: 80, height: 40).onTap { hits += 1 }"#);
    let hit = |buttons, hidden, action, link, selectable| {
        query(id, &[Input::Text("cursor"), Input::Int(202), Input::Int(680),
            Input::Bool(buttons), Input::Bool(hidden), action, Input::Bool(link),
            Input::Bool(false), Input::Bool(selectable)]).map(|v| v[4..].to_vec())
    };
    assert!(hit(false, false, Input::Null, false, false).is_none());
    assert_eq!(hit(true, false, Input::Null, false, false).unwrap(), b"pointingHand");
    assert_eq!(hit(true, false, Input::Null, false, true).unwrap(), b"iBeam");
    assert_eq!(hit(true, false, Input::Text("iBeam"), true, true).unwrap(), b"iBeam");
    assert_eq!(hit(true, true, Input::Text("iBeam"), false, true).unwrap(), b"pointingHand");
    assert!(crate::free(id));
}

#[test]
fn text_target_lends_the_hit_label_with_its_padding_and_identity() {
    let document = super::motion_tests::test_document(r#"VStack {
        for item in ["Alpha", "Beta"] key item {
            Text(item).selectable().padding(4).frame(width: 120, height: 32).id(item)
        }
    }"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let mut ids = Vec::new();
    for name in ["Alpha", "Beta"] {
        let frame = query(id, &[Input::Text("rect"), Input::Text(name), Input::Bool(true)]).unwrap();
        let origin = |at| f64::from_le_bytes(frame[at..at+8].try_into().unwrap()) as i64;
        let hit = query(id, &[Input::Text("textTarget"), Input::Int(origin(0) + 20), Input::Int(origin(8) + 14)]).unwrap();
        assert_eq!(f64::from_le_bytes(hit[0..8].try_into().unwrap()), 16.);
        assert_eq!(f64::from_le_bytes(hit[8..16].try_into().unwrap()), 10.);
        let identity = i64::from_le_bytes(hit[16..24].try_into().unwrap());
        let kept = query(id, &[Input::Text("textTarget"), Input::Int(identity)]).unwrap();
        assert_eq!(&hit[16..], kept.as_slice());
        assert!(kept.windows(name.len()).any(|part| part == name.as_bytes()));
        ids.push(identity);
    }
    assert_ne!(ids[0], ids[1]);
    assert!(query(id, &[Input::Text("textTarget"), Input::Int(-1)]).is_none());
    assert!(crate::free(id));
}

#[test]
fn text_leaf_respects_the_requested_node_and_current_display_name() {
    let document = super::motion_tests::test_document(r#"VStack { Text("alpha").id("first"); Text("beta") }"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let (first, next) = {
        let handle = find::<PageHandle>(id).unwrap();
        let guard = handle.try_lock().unwrap();
        let snapshot = guard.as_ref().unwrap().page.snapshot().unwrap();
        let mut text = snapshot.session.instances().iter().filter(|i| i.kind == Kind::Text as u8);
        (i64::from(text.next().unwrap().node.0), i64::from(text.next().unwrap().node.0))
    };
    let read = |node, name| query(id, &[Input::Text("textLeaf"), Input::Int(node), Input::Text(name), Input::Int(-1)]);
    assert!(read(first, "first").unwrap().windows(5).any(|s| s == b"alpha"));
    assert!(read(next, "").unwrap().windows(4).any(|s| s == b"beta"));
    assert!(read(next, "first").is_none());
    assert!(read(first, "missing").is_none());
    assert!(crate::free(id));
}

#[test]
fn text_search_reads_visible_instances_with_their_scroll_owner() {
    let document = super::motion_tests::test_document(r#"ScrollView {
    VStack {
        Text("alpha")
        VStack { Text("invisible") }.opacity(0)
        Text("omega")
    }
}"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let data = query(id, &[Input::Text("findLeaves")]).unwrap();
    assert_eq!(u32::from_le_bytes(data[1..5].try_into().unwrap()), 2);
    assert_ne!(u32::from_le_bytes(data[13..17].try_into().unwrap()), u32::MAX);
    assert!(data.windows(5).any(|word| word == b"alpha"));
    assert!(data.windows(5).any(|word| word == b"omega"));
    assert!(!data.windows(9).any(|word| word == b"invisible"));
    assert!(crate::free(id));
}

struct RowMeasure<'a>(&'a mut super::Hosted);

impl super::TextHost for RowMeasure<'_> {
    fn text(&mut self, _: super::TextItem<'_>, _: f64) -> super::TextAnswer {
        super::TextAnswer { size: super::Size::default(), reusable: false }
    }

    fn image(&mut self, _: &str) -> super::Size { super::Size::default() }

    fn page_text_uses_session(&self) -> bool { true }

    fn page_text(&mut self, item: super::TextItem<'_>, width: f64, session: &super::Session<'_>, _: &[super::EvaluatedProperty], _: loom_runtime::model::Value) -> super::TextAnswer {
        self.0.text(&item, width, session).unwrap_or_else(|| self.text(item, width))
    }
}

fn search_list(snapshot: &loom_runtime::page::Snapshot<'_, '_>, node: u32) -> Option<(u32, super::InstanceId, f64)> {
    let session = snapshot.session;
    let mut lists = session.instances().iter().enumerate().filter(|(_, i)| i.node.0 == node && session.lazy_rows(i.identity).is_some());
    let (at, item) = lists.next()?;
    if lists.next().is_some() { return None; }
    use loom_runtime::layout::{tree::Kind, style::flag};
    if session.trust() != super::Trust::App || session.instances().get(item.parent? as usize)?.kind != Kind::List as u8 {
        return None;
    }
    let mut ancestor = Some(at as u32);
    while let Some(i) = ancestor {
        let source = session.instances().get(i as usize)?;
        let element = snapshot.layout.element(i as usize)?;
        let tree = &snapshot.layout.layout.tree;
        let inactive = !tree.n(element).kind.transparent()
            && tree.host(element).is_some_and(|pe| tree.n(pe).kind == Kind::Fits && tree.chosen(pe) != element);
        if inactive || tree.is_pager(element) || !tree.is_live(element) || tree.style(element).has(flag::HIDDEN)
            || source.properties.slice(session.properties())?.iter().any(|p| p.key == 22 && session.values().double(p.value).is_some_and(|v| v <= 0.)) {
            return None;
        }
        ancestor = source.parent;
    }
    let parent = snapshot.layout.element(item.parent? as usize)?;
    let width = snapshot.layout.layout.tree.n(parent).frame.width;
    (width.is_finite() && width > 0.).then_some((at.try_into().ok()?, item.identity, width))
}

fn search_row(w: &mut Writer, session: &super::Session<'_>, layout: &loom_runtime::layout::page::PageLayout, at: usize) -> Option<()> {
    use loom_runtime::layout::{style::flag, tree::Kind};
    let items = session.instances();
    let row = items.get(at)?;
    w.value(session.values(), row.row_key?, 0)?;
    w.byte(0)?;
    let start = w.0.len();
    w.u32(0)?;
    let tree = &layout.layout.tree;
    let mut visible = vec![true];
    let mut count = 0u32;
    let mut bytes = Vec::new();
    for (i, item) in items.iter().enumerate().skip(at + 1) {
        let Some(parent) = item.parent.and_then(|p| (p as usize).checked_sub(at)) else { break };
        let element = layout.element(i)?;
        let props = item.properties.slice(session.properties())?;
        let shown = *visible.get(parent)? && tree.is_live(element) && !tree.style(element).has(flag::HIDDEN)
            && !props.iter().any(|p| p.key == 22 && session.values().double(p.value).is_some_and(|v| v <= 0.));
        visible.push(shown);
        if !shown || item.kind != Kind::Text as u8 || props.iter().any(|p| p.key == 244 && !matches!(p.value, loom_runtime::model::Value::Null)) {
            continue;
        }
        let frame = tree.n(element).frame;
        if frame.width <= 0. || frame.height <= 0. { continue; }
        bytes.clear();
        host::append_element(session, i as u32, &mut bytes)?;
        w.u32(item.node.0)?;
        w.u32(crate::mac_display::name(items, i))?;
        w.u32(u32::MAX)?;
        w.floats(&[frame.width, frame.height])?;
        w.count(bytes.len())?;
        w.put(&bytes)?;
        w.byte(u8::from(layout.is_uncovered(element)))?;
        count += 1;
    }
    w.0[start..start + 4].copy_from_slice(&count.to_le_bytes());
    Some(())
}

#[test]
fn find_reads_one_unmounted_row_without_changing_the_live_window() {
    let document = super::motion_tests::test_document(r#"ScrollView { List { for i in range(200) key i { Text("term \(i)").frame(height: 40) } } }.frame(width: 300, height: 120)"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let before = query(id, &[Input::Text("findLeaves")]).unwrap();
    let handle = find::<PageHandle>(id).unwrap();
    let node = {
        let mut guard = handle.lock().unwrap();
        let snapshot = guard.as_mut().unwrap().page.snapshot().unwrap();
        snapshot.session.instances().iter().find(|i| snapshot.session.lazy_rows(i.identity).is_some()).unwrap().node.0
    };
    let get = |name, row| query(id, &[Input::Text(name), Input::Int(i64::from(node)), Input::Int(row)]);
    let scope = query(id, &[Input::Text("findScope"), Input::Int(i64::from(node))]).unwrap();
    assert_eq!(u32::from_le_bytes(scope[..4].try_into().unwrap()), 200);
    let node_of_text = u32::from_le_bytes(before[5..9].try_into().unwrap());
    let ordinal = u32::from_le_bytes(before[9..13].try_into().unwrap());
    let rect = [Input::Int(1), Input::Int(40), Input::Int(52), Input::Int(16)];
    let target = query(id, &[Input::Text("findReveal"), Input::Int(node_of_text.into()), Input::Int(ordinal.into()), Input::Int(2), Input::List(&[Input::List(&rect)])]).unwrap();
    assert_eq!(target.len(), 13);
    assert_eq!(target[4], 0);
    assert!(f64::from_le_bytes(target[5..].try_into().unwrap()).is_finite());
    let live = get("findRow", 0).unwrap();
    assert!(live.windows(6).any(|s| s == b"term 0"));
    let next = get("findRow", 177).unwrap();
    assert!(next.windows(8).any(|s| s == b"term 177"));
    assert!(get("findRow", 201).is_none());
    assert!(get("findRowTarget", 177).is_some());
    assert_eq!(query(id, &[Input::Text("findLeaves")]).unwrap(), before);
    assert!(crate::free(id));
}

#[test]
fn holding_a_key_inside_an_underestimated_row_measures_it_first() {
    let id = super::motion_tests::test_page(include_str!("../../../../Tests/Fixtures/held-underestimated.loom"));
    let handle = find::<PageHandle>(id).unwrap();
    let scroll = {
        let mut guard = handle.lock().unwrap();
        let snapshot = guard.as_mut().unwrap().page.snapshot().unwrap();
        Input::Int(snapshot.session.instances().iter().position(|i| i.kind == 12).unwrap() as i64)
    };
    query(id, &[Input::Text("holdRow"), scroll, Input::Int(50), Input::Double(-456.), Input::Bool(false)]).unwrap();
    {
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        super::perform(live, live.surface, &[], &[], super::Output::Advance).unwrap();
    }
    let shown = query(id, &[Input::Text("heldRow"), scroll, Input::Double(0.)]).unwrap();
    assert_eq!(i64::from_le_bytes(shown[9..].try_into().unwrap()), 50);
    assert_eq!(f64::from_le_bytes(shown[..8].try_into().unwrap()), -456.);
    assert!(crate::free(id));
}

#[test]
fn holding_a_key_keeps_the_same_row_in_the_window_across_insertions() {
    use super::{Event, SlotId, Output};
    let id = super::motion_tests::test_page("state rows = []\nScrollView { List(spacing: 0) { for i in rows key i { Rect().frame(height: 40) } } }.frame(width: 200, height: 150)");
    let handle = find::<PageHandle>(id).unwrap();
    let show = |items: std::ops::Range<i64>, height| {
        let mut guard = handle.lock().unwrap();
        let live = guard.as_mut().unwrap();
        let values: Vec<_> = items.map(Input::Int).collect();
        let surface = super::Surface { viewport: super::Size {width: 200., height}, ..live.surface };
        super::perform(live, surface, &[Event::Set(SlotId(0), Input::List(&values))], &[], Output::Advance).unwrap();
    };
    show(0..100, 150.);
    let scroll = {
        let mut guard = handle.lock().unwrap();
        let snapshot = guard.as_mut().unwrap().page.snapshot().unwrap();
        let at = snapshot.session.instances().iter().position(|i| i.kind == 12).unwrap();
        Input::Int(at as i64)
    };
    let held = || query(id,&[Input::Text("heldRow"),scroll,Input::Double(0.)]).unwrap();
    let first = held();
    for (slide, key, y) in [(18., 0, -18.), (39.5, 1, 0.5), (48., 1, -8.), (80., 2, 0.)] {
        let shown = query(id, &[Input::Text("heldRow"), scroll, Input::Double(slide)]).unwrap();
        assert_eq!(i64::from_le_bytes(shown[9..].try_into().unwrap()), key);
        assert_eq!(f64::from_le_bytes(shown[..8].try_into().unwrap()), y);
    }
    query(id,&[Input::Text("holdRow"),scroll,Input::Int(67),Input::Double(8.),Input::Bool(false)]).unwrap();
    show(-5..100, 150.);
    let row = held();
    assert_ne!(first,row);
    assert_eq!(f64::from_le_bytes(row[..8].try_into().unwrap()),8.);
    assert_eq!(i64::from_le_bytes(row[9..].try_into().unwrap()), 67);
    show(-12..100, 150.);
    assert_eq!(held(),row);
    show(-12..100, 1360.);
    let bottom = held();
    assert_eq!(f64::from_le_bytes(bottom[..8].try_into().unwrap()), 0.);
    assert_eq!(i64::from_le_bytes(bottom[9..].try_into().unwrap()), 66);
    query(id, &[Input::Text("holdRow"), scroll, Input::Int(67), Input::Double(-130.), Input::Bool(false)]).unwrap();
    show(-12..100, 150.);
    query(id,&[Input::Text("releaseRow"),scroll]).unwrap();
    let clipped = held();
    assert_eq!(i64::from_le_bytes(clipped[9..].try_into().unwrap()), 70);
    assert_eq!(f64::from_le_bytes(clipped[..8].try_into().unwrap()), -10.);
    assert!(crate::free(id));
}

#[test]
fn measure_honors_both_limits_without_replacing_placed_frames() {
    let document = super::motion_tests::test_document(r#"Rect().fillWidth().fillHeight().id("box")"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let frame = || query(id, &[Input::Text("frame"), Input::Text("box")]).unwrap();
    let before = frame();
    let measure = |height| query(id, &[Input::Text("measure"), Input::Double(91.5), height]);
    let answer = measure(Input::Int(43)).unwrap();
    assert_eq!(answer, [91.5_f64.to_le_bytes(), 43_f64.to_le_bytes()].concat());
    assert!(measure(Input::Null).is_none());
    assert_eq!(measure(Input::Int(-1)), query(id, &[Input::Text("measure"), Input::Double(91.5)]));
    assert_eq!(frame(), before);
    assert!(crate::free(id));
}

#[test]
fn context_menu_handles_segments_empty_space_and_natural_measure() {
    let document = super::motion_tests::test_document(r#"state picked = -1
VStack(spacing: 0) {
    Segments(titles: ["One", "Two", "Three"], selected: 0).frame(width: 240, height: 34).onMenu { picked = segment }.id("s")
    Rect().frame(width: 240, height: 40)
    Text("hello")
}"#);
    let hex: String = document.iter().map(|byte| format!("{byte:02x}")).collect();
    let id = host::tests::hosted(&hex, 1);
    let choice = query(id, &[Input::Text("segmentSelection"), Input::Text("s")]).unwrap();
    assert_eq!(&choice[..5], &[1, 0, 0, 0, 0]);
    assert_eq!(choice.len(), 37);
    let slots = query(id, &[Input::Text("segmentSlots"), Input::Text("s")]).unwrap();
    let f64_at = |b: &[u8], i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let (fx, fy) = (f64_at(&slots, 0), f64_at(&slots, 8));
    let count = u32::from_le_bytes(slots[32..36].try_into().unwrap()) as usize;
    assert_eq!(count, 3);
    for expected in 0..3usize {
        let off = 36 + expected * 32;
        let sx = f64_at(&slots, off) + f64_at(&slots, off + 16) / 2.;
        let hit = query(id, &[Input::Text("contextMenu"), Input::Double(fx + sx), Input::Double(fy + 17.), Input::Bool(true)]).unwrap();
        assert_eq!(hit[0], 2);
        assert_eq!(i64::from_le_bytes(hit[61..69].try_into().unwrap()), expected as i64);
    }
    let miss = query(id, &[Input::Text("contextMenu"), Input::Double(fx + 20.), Input::Double(fy + 50.), Input::Bool(true)]).unwrap();
    assert_eq!(miss, [0]);
    let text_fb = query(id, &[Input::Text("contextMenu"), Input::Double(fx + 120.), Input::Double(fy + 80.), Input::Bool(true)]).unwrap();
    assert_eq!(text_fb, [1]);
    let text_no_menu = query(id, &[Input::Text("contextMenu"), Input::Double(fx + 120.), Input::Double(fy + 80.), Input::Bool(false)]).unwrap();
    assert_eq!(text_no_menu, [0]);
    let measured = query(id, &[Input::Text("measure"), Input::Double(-1.)]).unwrap();
    assert_eq!(measured.len(), 16);
    assert!(f64_at(&measured, 0) >= 240. && f64_at(&measured, 8) >= 74.);
    assert!(crate::free(id));
}

#[test]
fn find_handles_offscreen_scroll_reveal_clip_and_inactive_lists() {
    let hex_of = |src: &str| {
        let doc = super::motion_tests::test_document(src);
        doc.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let id = host::tests::hosted(&hex_of(r#"VStack(spacing: 0) {
        ScrollView {
            VStack(spacing: 0) {
                Rect().frame(height: 180)
                Text("target")
                Rect().frame(height: 180)
            }
        }.frame(width: 200, height: 100)
    }"#), 1);
    let data = query(id, &[Input::Text("findLeaves")]).unwrap();
    assert_eq!(u32::from_le_bytes(data[1..5].try_into().unwrap()), 1);
    let node = u32::from_le_bytes(data[5..9].try_into().unwrap());
    let ordinal = u32::from_le_bytes(data[9..13].try_into().unwrap());
    let rect = [Input::Double(0.), Input::Double(0.), Input::Double(40.), Input::Double(16.)];
    let reveal = query(id, &[Input::Text("findReveal"), Input::Int(node.into()), Input::Int(ordinal.into()), Input::Double(2.), Input::List(&[Input::List(&rect)]), Input::Bool(true)]).unwrap();
    assert_eq!(reveal.len(), 13);
    assert_eq!(reveal[4], 0);
    assert!(f64::from_le_bytes(reveal[5..].try_into().unwrap()) > 100.);
    assert!(crate::free(id));
    for src in [
        r#"ViewThatFits { ScrollView { List { for i in range(10) { Text("a") } } }.frame(width: 1000) Text("b") }"#,
        r#"state p = 0
Pager(selection: $p) { Text("a") ScrollView { List { for i in range(10) { Text("b") } } } }"#,
    ] {
        let id = host::tests::hosted(&hex_of(src), 1);
        let handle = find::<PageHandle>(id).unwrap();
        let node = {
            let mut g = handle.lock().unwrap();
            let s = g.as_mut().unwrap().page.snapshot().unwrap();
            s.session.instances().iter().find(|i| s.session.lazy_rows(i.identity).is_some()).unwrap().node.0
        };
        assert!(query(id, &[Input::Text("findScope"), Input::Int(i64::from(node))]).is_none());
        assert!(crate::free(id));
    }
}

#[test]
fn horizontal_swipe_and_pager_swipe_back_answer_from_rust() {
    let hex_of = |src: &str| {
        let doc = super::motion_tests::test_document(src);
        doc.iter().map(|b| format!("{b:02x}")).collect::<String>()
    };
    let id = host::tests::hosted(&hex_of(r##"VStack(spacing: 0) {
        Segments(titles: ["Alpha One", "Beta Two", "Gamma Three", "Delta Four", "Epsilon Five"], selected: 0).frame(width: 140, height: 34).id("s")
        ScrollView(.horizontal) { HStack(spacing: 0) { Rect().frame(width: 400, height: 40) } }.frame(width: 140, height: 40)
        Rect().frame(width: 140, height: 40).reveal(trailing: [["id": "del", "title": "Del", "color": "#ff0000"]]) { }
        Rect().frame(width: 140, height: 40)
    }"##), 1);
    let f64_at = |b: &[u8], i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    let slots = query(id, &[Input::Text("segmentSlots"), Input::Text("s")]).unwrap();
    let (fx, fy) = (f64_at(&slots, 0), f64_at(&slots, 8));
    let strip = query(id, &[Input::Text("horizontalSwipe"), Input::Double(fx + 70.), Input::Double(fy + 17.)]).unwrap();
    assert_eq!(strip, [1]);
    let hscroll = query(id, &[Input::Text("horizontalSwipe"), Input::Double(fx + 70.), Input::Double(fy + 54.)]).unwrap();
    assert_eq!(hscroll, [1]);
    let reveal = query(id, &[Input::Text("horizontalSwipe"), Input::Double(fx + 130.), Input::Double(fy + 94.)]).unwrap();
    assert_eq!(reveal[0], 2);
    assert!(f64_at(&reveal, 1) > 0. && f64_at(&reveal, 9) == 140.);
    let plain = query(id, &[Input::Text("horizontalSwipe"), Input::Double(fx + 70.), Input::Double(fy + 134.)]).unwrap();
    assert_eq!(plain, [0]);
    assert!(crate::free(id));
    for (page_index, expected) in [(0, 0u8), (1, 1u8)] {
        let src = format!("state p = {page_index}\nPager(selection: $p) {{ Text(\"a\") Text(\"b\") }}");
        let id = host::tests::hosted(&hex_of(&src), 1);
        assert_eq!(query(id, &[Input::Text("pagerBlocksSwipeBack")]).unwrap(), [expected]);
        let hit = |x| query(id, &[Input::Text("hitPager"), Input::Double(x), Input::Double(1.)]);
        assert!(hit(1.).is_some());
        assert!(hit(-1.).is_none());
        assert!(crate::free(id));
    }
}

#[test]
fn text_target_stops_at_the_named_control_in_front_of_the_label() {
    let document = super::motion_tests::test_document(r#"
        meta textInteractionOccluder = "cover"
        ZStack(alignment: .topLeading) {
            Text("[Select outside](route)").markdown().selectable().frame(width: 120, height: 32).id("label")
            Rect().frame(width: 40, height: 32).id("cover")
        }
    "#);
    let id = host::tests::hosted_document(&document, 1);
    let frame = query(id, &[Input::Text("rect"), Input::Text("label"), Input::Bool(true)]).unwrap();
    let origin = |at| f64::from_le_bytes(frame[at..at + 8].try_into().unwrap()) as i64;
    let hit = |x| query(id, &[Input::Text("textTarget"), Input::Int(origin(0) + x), Input::Int(origin(8) + 10)]);
    assert!(hit(20).is_none());
    assert!(hit(60).is_some());
    for kind in ["selectableTarget", "markupTarget"] {
        let target = |x| query(id, &[Input::Text(kind), Input::Int(origin(0) + x), Input::Int(origin(8) + 10)]);
        assert!(target(20).is_none());
        assert_eq!(target(60), hit(60));
    }
    let cover = query(id, &[Input::Text("lentRow"), Input::Text("cover")]).unwrap();
    let node = u32::from_le_bytes(cover[8..12].try_into().unwrap());
    let pose = [i64::from(node), 0, 1, 0, 0, 0, 1, 0, 40, 0, 1].map(Input::Int);
    let moved = |x| query(id, &[Input::Text("textTarget"), Input::Int(origin(0) + x), Input::Int(origin(8) + 10), Input::List(&pose)]);
    assert!(moved(20).is_some());
    assert!(moved(60).is_none());
    assert!(hit(20).is_none());
    assert!(hit(60).is_some());
    assert!(crate::free(id));
}
