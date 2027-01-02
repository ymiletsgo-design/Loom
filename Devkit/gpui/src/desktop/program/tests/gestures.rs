use super::*;
use gpui::{PinchEvent, ScrollDelta, ScrollEvent, TouchDragEvent, TouchPhase};

fn pinch(page: &Page, x: f32, y: f32, delta: f32, phase: TouchPhase) {
    page.input(PlatformInput::Pinch(PinchEvent { position: at(x, y), delta, phase, ..Default::default() }));
}

fn scroll(page: &Page, x: f32, y: f32, dx: f32, dy: f32) {
    page.input(PlatformInput::Scroll(ScrollEvent { position: at(x, y), delta: ScrollDelta::Pixels(at(dx, dy)), ..Default::default() }));
}

fn lift(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::Scroll(ScrollEvent { position: at(x, y), delta: ScrollDelta::Pixels(Point::default()), touch_phase: TouchPhase::Ended, ..Default::default() }));
}

fn finger(page: &Page, phase: TouchPhase, x: f32, y: f32) {
    page.input(PlatformInput::TouchDrag(TouchDragEvent { phase, start_position: at(x, y), position: at(x, y) }));
}

fn told(events: &[String]) -> Vec<String> {
    events.iter().map(|event| event.replace("Double(", "").replace("Bool(", "").replace("Text(\"", "").replace("Int(", "").replace(['"', ')'], "")).collect()
}

fn run(outer: &str, size: [f32; 2], steps: &[&dyn Fn(&Page, &Heard)]) -> (Vec<String>, Vec<String>) {
    let heard = Heard::default();
    let mut next = 0;
    let (outer, _) = film(outer, size, |_, page| {
        let Some(step) = steps.get(next) else { return false };
        next += 1;
        page.wait(1. / 60.);
        step(page, &heard);
        true
    });
    (told(&outer), told(&heard.take()))
}

fn inside(page: &Page, source: &str, heard: &Heard) {
    put_inside(page, "one", source, heard, "child");
}

const UNDER: &str = r#"VStack(spacing: 0) { Rect().frame(width: 200, height: 50); Media("one").frame(width: 200, height: 150) }.frame(width: 200, height: 200)"#;
const OLD: &str = r#"Rect().fillWidth().fillHeight().onMagnify { emit("old", magnification, ended, x, y, cancelled) }"#;
const NEW: &str = r#"Rect().fillWidth().fillHeight().onMagnify { emit("new", ended, cancelled) }"#;

#[test]
fn an_inner_page_takes_the_pinch_over_it_at_its_own_place() {
    let child = r#"Rect().fillWidth().fillHeight().onMagnify { emit("pinch", magnification, x, y) }"#;
    let (_, heard) = run(UNDER, [200., 200.], &[
        &|page, heard| inside(page, child, heard),
        &|page, _| pinch(page, 30., 60., 0., TouchPhase::Started),
        &|page, _| pinch(page, 30., 60., 0.25, TouchPhase::Moved),
    ]);
    assert_eq!(heard, ["child pinch 0.0 30.0 10.0", "child pinch 0.25 30.0 10.0"]);
}

#[test]
fn a_replaced_inner_page_hears_its_pinch_cancelled_at_the_last_point() {
    let (_, heard) = run(UNDER, [200., 200.], &[
        &|page, heard| inside(page, OLD, heard),
        &|page, _| pinch(page, 30., 60., 0., TouchPhase::Started),
        &|page, _| pinch(page, 40., 80., 0.5, TouchPhase::Moved),
        &|page, heard| inside(page, NEW, heard),
        &|page, _| pinch(page, 50., 90., 0., TouchPhase::Ended),
        &|page, _| pinch(page, 50., 90., 0., TouchPhase::Started),
        &|page, _| pinch(page, 50., 90., 0., TouchPhase::Ended),
    ]);
    assert_eq!(heard, ["child old 0.0 false 30.0 10.0 false", "child old 0.5 false 40.0 30.0 false", "child old 0.0 true 40.0 30.0 true", "child new false false", "child new true false"]);
}

#[test]
fn an_inner_page_that_leaves_or_is_hidden_hears_its_pinch_cancelled() {
    for inner in [r#"if shown { Media("one").frame(width: 200, height: 150) }"#, r#"Media("one").frame(width: 200, height: 150).hidden(!shown)"#] {
        let outer = format!("state shown = true\nVStack(spacing: 0) {{ Rect().frame(width: 200, height: 50); {inner} }}.frame(width: 200, height: 200)");
        let (_, heard) = run(&outer, [200., 200.], &[
            &|page, heard| inside(page, OLD, heard),
            &|page, _| pinch(page, 30., 60., 0., TouchPhase::Started),
            &|page, _| _ = page.set("shown", Input::Bool(false)),
            &|_, _| (),
            &|page, _| pinch(page, 30., 60., 0., TouchPhase::Ended),
        ]);
        assert_eq!(heard, ["child old 0.0 false 30.0 10.0 false", "child old 0.0 true 30.0 10.0 true"], "{inner}");
    }
}

#[test]
fn an_inner_page_takes_the_turn_over_it_and_its_replacement_cancels_it() {
    let turned = |x: f32, y: f32, degrees: f32, phase: u32| move |_: &Page, _: &Heard| crate::desktop::program::gestures::pinched(true, phase, x, y, degrees);
    let old = r#"Rect().fillWidth().fillHeight().onRotate { emit("old", degrees, x, y, cancelled) }"#;
    let (began, changed, late) = (turned(30., 60., 0., 0), turned(40., 80., 6., 1), turned(50., 90., 6., 1));
    let (_, heard) = run(UNDER, [200., 200.], &[
        &|page, heard| inside(page, old, heard),
        &began,
        &changed,
        &|page, heard| inside(page, "Rect()", heard),
        &late,
    ]);
    assert_eq!(heard, ["child old 0.0 30.0 10.0 false", "child old 6.0 40.0 30.0 false", "child old 0.0 40.0 30.0 true"]);
}

#[test]
fn a_dragged_page_that_left_does_not_keep_the_next_pinch() {
    let dragged = r#"Rect().fillWidth().fillHeight().onDrag { }.onMagnify { emit("old", ended, cancelled) }"#;
    let outer = r#"Media("one").frame(width: 200, height: 200)"#;
    let (_, heard) = run(outer, [200., 200.], &[
        &|page, heard| inside(page, dragged, heard),
        &|page, _| hold(page, 20., 50.),
        &|page, _| mouse_at(page, 80., 90., true),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Started),
        &|page, heard| inside(page, NEW, heard),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Started),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Ended),
        &|page, _| let_go(page, 20., 50.),
    ]);
    assert_eq!(heard, ["child old false false", "child old true true", "child new false false", "child new true false"]);
}

#[test]
fn a_pinch_stays_with_the_page_whose_dragged_view_takes_it() {
    let outer = r#"VStack(spacing: 0) {
        Rect().frame(width: 200, height: 100).onPress { }.onMagnify { emit("parent", y, ended) }
        Media("one").frame(width: 200, height: 100)
    }.frame(width: 200, height: 200)"#;
    let child = r#"Rect().fillWidth().fillHeight().onDrag { }.onMagnify { emit("pinch", y, ended) }"#;
    let (parent, heard) = run(outer, [200., 200.], &[
        &|page, heard| inside(page, child, heard),
        &|page, _| hold(page, 20., 50.),
        &|page, _| mouse_at(page, 20., 150., true),
        &|page, _| pinch(page, 20., 150., 0., TouchPhase::Started),
        &|page, _| pinch(page, 20., 150., 0., TouchPhase::Ended),
        &|page, _| let_go(page, 20., 150.),
        &|page, _| hold(page, 20., 150.),
        &|page, _| mouse_at(page, 20., 50., true),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Started),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Ended),
        &|page, _| let_go(page, 20., 50.),
    ]);
    assert_eq!(parent, ["parent 150.0 false", "parent 150.0 true"]);
    assert_eq!(heard, ["child pinch -50.0 false", "child pinch -50.0 true"]);
}

#[test]
fn a_drag_without_magnification_leaves_the_pinch_to_the_page_under_the_pointer() {
    let outer = r#"VStack(spacing: 0) {
        Rect().frame(width: 200, height: 100).onMagnify { emit("parent", ended) }
        Media("one").frame(width: 200, height: 100)
    }.frame(width: 200, height: 200)"#;
    let (parent, _) = run(outer, [200., 200.], &[
        &|page, heard| inside(page, "Rect().fillWidth().fillHeight().onDrag { }", heard),
        &|page, _| hold(page, 20., 150.),
        &|page, _| mouse_at(page, 20., 50., true),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Started),
        &|page, _| pinch(page, 20., 50., 0., TouchPhase::Ended),
        &|page, _| let_go(page, 20., 50.),
    ]);
    assert_eq!(parent, ["parent false", "parent true"]);
}

#[test]
fn a_finger_asks_an_inner_page_at_its_own_place() {
    let child = r#"state v = 0.0
        VStack { Slider(value: $v, min: 0, max: 100).frame(width: 200, height: 20).onChange { emit("value", v > 40 && v < 60) }; Spacer() }"#;
    let (_, heard) = run(UNDER, [200., 200.], &[
        &|page, heard| inside(page, child, heard),
        &|page, _| finger(page, TouchPhase::Started, 100., 10.),
        &|page, _| finger(page, TouchPhase::Ended, 100., 10.),
        &|page, _| finger(page, TouchPhase::Started, 100., 60.),
        &|page, _| finger(page, TouchPhase::Ended, 100., 60.),
    ]);
    assert_eq!(heard, ["child value true"]);
}

#[test]
fn a_list_around_an_inner_page_still_scrolls_under_a_finger() {
    let child = r#"Rect().frame(width: 200, height: 50).onDrag { emit("drag") }"#;
    for (outer, drags) in [
        (r#"ScrollView { VStack(spacing: 0) { Media("one").frame(width: 200, height: 50); Rect().frame(width: 200, height: 400) } }.frame(width: 200, height: 200)"#, false),
        (r#"VStack(spacing: 0) { Media("one").frame(width: 200, height: 50); Rect().frame(width: 200, height: 150) }.frame(width: 200, height: 200)"#, true),
    ] {
        let (_, heard) = run(outer, [200., 200.], &[
            &|page, heard| inside(page, child, heard),
            &|page, _| finger(page, TouchPhase::Started, 100., 10.),
            &|page, _| finger(page, TouchPhase::Moved, 150., 10.),
            &|page, _| finger(page, TouchPhase::Ended, 150., 10.),
        ]);
        assert_eq!(!heard.is_empty(), drags, "{outer} {heard:?}");
    }
}

#[test]
fn an_open_menu_keeps_the_finger_from_the_slider_of_a_page_below() {
    let outer = r#"VStack(spacing: 0) { Media("one").frame(width: 200, height: 20); Rect().frame(width: 200, height: 180).onMenu { emit("menu") } }.frame(width: 200, height: 200)"#;
    let inner = r#"state v = 0.0
        Slider(value: $v, min: 0, max: 100).onChange { emit("value") }"#;
    let open = RefCell::new(Vec::new());
    let note: &dyn Fn(&Page, &Heard) = &|page, _| open.borrow_mut().push(page.shows_menu() || page.has_popup());
    let (_, heard) = run(outer, [200., 200.], &[
        &|page, heard| inside(page, inner, heard),
        &|page, _| page.click([20., 100.], true),
        note,
        &|page, _| finger(page, TouchPhase::Started, 100., 10.),
        note,
        &|page, _| finger(page, TouchPhase::Ended, 100., 10.),
        &|page, _| press(page, "escape"),
        &|page, _| finger(page, TouchPhase::Started, 150., 10.),
        &|page, _| finger(page, TouchPhase::Ended, 150., 10.),
    ]);
    assert_eq!(open.into_inner(), [true, true]);
    assert_eq!(heard.iter().filter(|line| *line == "child value").count(), 1, "{heard:?}");
}

fn offset(page: &Page) -> f64 {
    loom_bridge::scroll_places(page.0.id, loom_bridge::Point { x: 100., y: 150. }).first().map_or(-1., |place| place[1])
}

const LIVE: &str = "import scroll\non liveScroll(phase, y, id, t) { emit(\"live\", phase, y, id) }\n";

#[test]
fn an_inner_page_that_leaves_in_the_middle_of_a_scroll_hears_its_end() {
    let outer = r#"state shown = true
        VStack { if shown { Media("one").frame(width: 200, height: 80) } }.frame(width: 200, height: 200)"#;
    let live = format!("{LIVE}ScrollView {{ Rect().frame(height: 600) }}.id(\"feed\")");
    let view = r#"Rect().fillWidth().fillHeight().onScroll { emit("view", phase, dy) }"#;
    for (child, expected) in [
        (live.as_str(), &["child live began 0.0 feed", "child live changed 20.0 feed", "child live ended 20.0 feed"][..]),
        (view, &["child view began -20.0", "child view cancelled 0.0"][..]),
    ] {
        let (_, heard) = run(outer, [200., 200.], &[
            &|page, heard| inside(page, child, heard),
            &|_, _| (),
            &|page, _| scroll(page, 100., 100., 0., -20.),
            &|page, _| _ = page.set("shown", Input::Bool(false)),
            &|page, _| page.wait(0.125),
            &|page, _| page.wait(1.),
        ]);
        assert_eq!(heard, expected);
    }
}

#[test]
fn a_notch_glides_in_a_list_and_stops_under_a_finger() {
    let outer = r#"ScrollView { Rect().frame(width: 200, height: 900) }.frame(width: 200, height: 200)"#;
    let places = RefCell::new(Vec::new());
    let notch = |page: &Page| {
        let view = page.0.view.get();
        page.0.view.set(View { is_capturing: false, ..view });
        page.scroll([100., 100.], [0., -120.], false, 0);
        page.0.view.set(view);
    };
    let read: &dyn Fn(&Page, &Heard) = &|page, _| places.borrow_mut().push(offset(page));
    let mut steps: Vec<&dyn Fn(&Page, &Heard)> = vec![&|_, _| ()];
    let first: &dyn Fn(&Page, &Heard) = &|page, _| notch(page);
    steps.push(first);
    steps.extend([read; 60]);
    run(outer, [200., 200.], &steps);
    let places = places.into_inner();
    let mut distinct = places.clone();
    distinct.dedup();
    assert!(distinct.len() > 5, "{places:?}");
    assert_eq!(places.last(), Some(&120.));
}

#[test]
fn a_trackpad_scroll_in_another_pane_stops_a_gliding_notch() {
    let outer = r#"VStack(spacing: 0) { Media("one").frame(width: 200, height: 100); ScrollView { Rect().frame(width: 200, height: 900) }.frame(width: 200, height: 100) }.frame(width: 200, height: 200)"#;
    for (steps, started) in [(0, false), (1, true), (1, false), (2, false)] {
        let inner = RefCell::new(None);
        let places = RefCell::new(Vec::new());
        let put = |page: &Page, heard: &Heard| {
            *inner.borrow_mut() = Some(put_inside(page, "one", "ScrollView { Rect().frame(width: 200, height: 900) }.fillWidth().fillHeight()", heard, "child"));
        };
        let notch = |page: &Page, _: &Heard| {
            let all = page.tree();
            all.iter().for_each(|page| page.0.view.set(View { is_capturing: false, ..page.0.view.get() }));
            page.scroll([100., 50.], [0., -120.], false, 0);
            all.iter().for_each(|page| page.0.view.set(View { is_capturing: true, ..page.0.view.get() }));
        };
        let change = |page: &Page, _: &Heard| {
            mouse_at(page, 100., 150., false);
            for step in 0..steps {
                let touch_phase = if started && step == 0 { TouchPhase::Started } else { TouchPhase::Moved };
                page.input(PlatformInput::Scroll(ScrollEvent { position: at(100., 150.), delta: ScrollDelta::Pixels(at(0., -10.)), touch_phase, ..Default::default() }));
            }
        };
        let read: &dyn Fn(&Page, &Heard) = &|page, _| places.borrow_mut().push((offset_at(inner.borrow().as_ref().unwrap(), 50.), offset(page)));
        let mut actions = vec![&put as &dyn Fn(&Page, &Heard), &|_, _| (), &notch, read, &change];
        actions.extend([read; 60]);
        run(outer, [200., 200.], &actions);
        let places = places.into_inner();
        let (last, other) = *places.last().unwrap();
        if steps == 0 {
            assert_eq!((last, other), (120., 0.));
        } else {
            assert!(last < 120. && other > 0., "{steps} steps, started={started}: {last}, {other}");
            assert_eq!(last, places[1].0);
        }
    }
}

#[test]
fn a_notch_glides_in_an_inner_list_after_the_pointer_left_it() {
    let places = RefCell::new(Vec::new());
    let inner = RefCell::new(None);
    let notch = |page: &Page| {
        let all = page.tree();
        all.iter().for_each(|page| page.0.view.set(View { is_capturing: false, ..page.0.view.get() }));
        page.scroll([100., 50.], [0., -120.], false, 0);
        all.iter().for_each(|page| page.0.view.set(View { is_capturing: true, ..page.0.view.get() }));
    };
    let read: &dyn Fn(&Page, &Heard) = &|_, _| places.borrow_mut().push(offset_at(inner.borrow().as_ref().unwrap(), 50.));
    let put: &dyn Fn(&Page, &Heard) = &|page, heard| {
        *inner.borrow_mut() = Some(put_inside(page, "one", "ScrollView { Rect().frame(width: 200, height: 900) }.fillWidth().fillHeight()", heard, "child"));
    };
    let first: &dyn Fn(&Page, &Heard) = &|page, _| notch(page);
    let away: &dyn Fn(&Page, &Heard) = &|page, _| mouse_at(page, 100., 150., false);
    let mut steps = vec![put, &|_, _| (), first, away];
    steps.extend([read; 60]);
    run(r#"VStack(spacing: 0) { Media("one").frame(width: 200, height: 100); Rect().frame(width: 200, height: 100) }.frame(width: 200, height: 200)"#, [200., 200.], &steps);
    assert_eq!(places.into_inner().last(), Some(&120.));
}

fn offset_at(page: &Page, y: f64) -> f64 {
    loom_bridge::scroll_places(page.0.id, loom_bridge::Point { x: 100., y }).first().map_or(-1., |place| place[1])
}

const HEARS_WINDOW: &str = "on windowInput(kind, dx, dy, phase, precise, over, momentum) { emit(\"window\", kind, phase, over) }\n";

#[test]
fn a_page_inside_hears_a_press_anywhere_in_the_window() {
    let outer = format!("{HEARS_WINDOW}VStack(spacing: 0) {{ Rect().frame(width: 200, height: 100); Media(\"one\").frame(width: 200, height: 100) }}.frame(width: 200, height: 200)");
    let child = format!("{HEARS_WINDOW}Rect().fillWidth().fillHeight()");
    let (window, heard) = run(&outer, [200., 200.], &[
        &|page, heard| inside(page, &child, heard),
        &|_, _| (),
        &|page, _| click(page, 50., 50.),
        &|page, _| click(page, 50., 150.),
    ]);
    assert_eq!(window, ["window press  true", "window press  true"]);
    assert_eq!(heard, ["child window press  false", "child window press  true"]);
}

#[test]
fn the_window_and_the_pages_inside_hear_each_step_of_a_scroll_once() {
    let outer = format!("{HEARS_WINDOW}VStack(spacing: 0) {{ Media(\"one\").frame(width: 200, height: 40); Rect().frame(width: 200, height: 40) }}.frame(width: 200, height: 80)");
    let child = format!("{HEARS_WINDOW}Rect().fillWidth().fillHeight().onScroll {{ emit(\"view\", phase) }}");
    let (window, heard) = run(&outer, [200., 80.], &[
        &|page, heard| inside(page, &child, heard),
        &|page, _| mouse_at(page, 100., 20., false),
        &|page, _| scroll(page, 100., 20., 0., -20.),
        &|page, _| scroll(page, 100., 60., 0., -20.),
        &|page, _| scroll(page, 100., 20., 0., -20.),
        &|page, _| lift(page, 100., 20.),
    ]);
    assert_eq!(window, ["window scroll began true", "window scroll changed true", "window scroll changed true", "window scroll ended true"]);
    assert_eq!(heard, [
        "child window scroll began true", "child view began",
        "child window scroll changed false", "child view changed",
        "child window scroll changed true", "child view changed",
        "child window scroll ended true", "child view ended",
    ]);
}

#[test]
fn the_window_hears_a_press_over_a_page_inside_before_it_and_may_take_it_away() {
    for (outer, expected) in [
        ("state hint = true\non windowInput(kind) { hint = false }\nZStack { Media(\"one\").fillWidth().fillHeight(); if hint { Rect().fillWidth().fillHeight().onTap { emit(\"tap\") } } }.frame(width: 200, height: 200)", &["child window press  true"][..]),
        ("state shown = true\non windowInput(kind) { shown = false }\nVStack { if shown { Media(\"one\").fillWidth().fillHeight() } }.frame(width: 200, height: 200)", &[]),
        ("state shown = true\non windowInput(kind) { shown = false }\nMedia(\"one\").fillWidth().fillHeight().hidden(!shown).frame(width: 200, height: 200)", &[]),
    ] {
        let child = format!("{HEARS_WINDOW}Rect().fillWidth().fillHeight()");
        let (window, heard) = run(outer, [200., 200.], &[
            &|page, heard| inside(page, &child, heard),
            &|_, _| (),
            &|page, _| click(page, 100., 100.),
        ]);
        assert_eq!((window, heard), (Vec::new(), expected.iter().map(|line| line.to_string()).collect()), "{outer}");
    }
}

#[test]
fn a_view_is_dragged_with_the_left_button() {
    let (heard, _) = run(r#"Rect().frame(width: 200, height: 200).onDrag { emit("drag", ended) }"#, [200., 200.], &[
        &|page, _| hold(page, 20., 50.),
        &|page, _| mouse_at(page, 80., 90., true),
        &|page, _| let_go(page, 80., 90.),
    ]);
    assert_eq!(heard, ["drag false", "drag true"]);
}

#[test]
fn a_finger_stops_the_glide_of_a_notch() {
    let outer = r#"ScrollView { Rect().frame(width: 200, height: 900) }.frame(width: 200, height: 200)"#;
    let places = RefCell::new(Vec::new());
    let notch: &dyn Fn(&Page, &Heard) = &|page, _| {
        let view = page.0.view.get();
        page.0.view.set(View { is_capturing: false, ..view });
        page.scroll([100., 100.], [0., -120.], false, 0);
        page.0.view.set(view);
    };
    let read: &dyn Fn(&Page, &Heard) = &|page, _| places.borrow_mut().push(offset(page));
    let down: &dyn Fn(&Page, &Heard) = &|page, _| finger(page, TouchPhase::Started, 100., 100.);
    let mut steps = vec![notch, read, read, down];
    steps.extend([read; 30]);
    run(outer, [200., 200.], &steps);
    let places = places.into_inner();
    assert!(places.last().is_some_and(|&last| last < 120.), "{places:?}");
}

#[test]
fn an_open_edit_menu_keeps_the_finger_from_a_slider() {
    let source = r#"state v = 0.0
        state t = ""
        VStack(spacing: 0) { Slider(value: $v, min: 0, max: 100).frame(width: 200, height: 20).onChange { v = newValue; emit("value") }; TextField("Name", text: $t).frame(width: 200, height: 30); Spacer() }"#;
    let open = RefCell::new(Vec::new());
    let note: &dyn Fn(&Page, &Heard) = &|page, _| open.borrow_mut().push(page.shows_menu() || page.has_popup());
    let (heard, _) = run(source, [200., 200.], &[
        &|page, _| page.click([100., 35.], true),
        note,
        &|page, _| finger(page, TouchPhase::Started, 100., 10.),
        &|page, _| {
            assert!(!super::super::super::touch::DRAG.get().claimed());
            finger(page, TouchPhase::Ended, 100., 10.);
        },
        note,
        &|page, _| press(page, "escape"),
        &|page, _| finger(page, TouchPhase::Started, 150., 10.),
        &|page, _| finger(page, TouchPhase::Ended, 150., 10.),
    ]);
    assert_eq!(open.into_inner(), [true, true]);
    assert_eq!(heard.iter().filter(|line| *line == "value").count(), 1, "{heard:?}");
}

#[test]
fn a_finger_asks_each_inner_page_at_its_own_place() {
    use TouchPhase::{Ended, Moved, Started};
    let window = r#"VStack(spacing: 0, alignment: .leading) {
        Rect().frame(width: 200, height: 10)
        HStack(spacing: 0) { Rect().frame(width: 60, height: 20); Media("one").frame(width: 100, height: 20) }
        Rect().frame(width: 200, height: 10)
        HStack(spacing: 0) { Rect().frame(width: 60, height: 40); Media("two").frame(width: 100, height: 40) }
        Rect().frame(width: 200, height: 20)
        HStack(spacing: 0) { Rect().frame(width: 60, height: 60); Media("three").frame(width: 100, height: 60) }
        Spacer()
    }.frame(width: 200, height: 200)"#;
    let slider = r#"state v = 0.0
        Slider(value: $v, min: 0, max: 100).frame(width: 100, height: 20).onChange { v = newValue; emit("value", str(round(newValue))) }"#;
    let card = r#"Rect().frame(width: 100, height: 40).onDrag { emit("drag", str(round(dx)), ended) }"#;
    let list = r#"ScrollView { VStack(spacing: 0) { Media("row").frame(width: 100, height: 40); Rect().frame(width: 100, height: 260) } }.fillWidth().fillHeight()"#;
    let claims = RefCell::new(Vec::new());
    let note = || claims.borrow_mut().push(super::super::super::touch::DRAG.get().claimed());
    let touch = |page: &Page, phase, x, y| {
        note();
        finger(page, phase, x, y);
    };
    let (_, heard) = run(window, [200., 200.], &[
        &|page, heard| {
            _ = put_inside(page, "one", slider, heard, "slider");
            _ = put_inside(page, "two", card, heard, "card");
            let held = put_inside(page, "three", list, heard, "list");
            _ = put_inside(&held, "row", card, heard, "row");
        },
        &|_, _| (),
        &|_, _| (),
        &|page, _| touch(page, Started, 30., 20.),
        &|page, _| touch(page, Ended, 30., 20.),
        &|page, _| touch(page, Started, 110., 20.),
        &|page, _| touch(page, Ended, 110., 20.),
        &|page, _| touch(page, Started, 80., 60.),
        &|page, _| touch(page, Moved, 100., 60.),
        &|page, _| touch(page, Ended, 100., 60.),
        &|page, _| touch(page, Started, 80., 120.),
        &|page, _| {
            note();
            long(page, 80., 120.);
        },
        &|page, _| touch(page, Moved, 100., 120.),
        &|page, _| touch(page, Ended, 100., 120.),
        &|_, _| note(),
    ]);
    assert_eq!(claims.into_inner()[1..], [false, false, true, false, true, true, false, false, true, true, false]);
    assert_eq!(heard, ["slider value 50", "card drag 20 false", "card drag 20 true", "row drag 20 false", "row drag 20 true"]);
}

fn long(page: &Page, x: f32, y: f32) {
    page.input(PlatformInput::LongPress(gpui::LongPressEvent { position: at(x, y), phase: TouchPhase::Started, ..Default::default() }));
}

#[test]
fn the_app_views_are_offered_each_step_of_a_pinch_and_a_turn_before_the_page() {
    let offers = RefCell::new(Vec::new());
    let note: &dyn Fn(&Page, &Heard) = &|_, _| offers.borrow_mut().extend(window::take_asked().into_iter().filter(|asked| asked.starts_with("pinch")));
    let turned = |phase: u32, degrees: f32| move |_: &Page, _: &Heard| crate::desktop::program::gestures::pinched(true, phase, 30., 60., degrees);
    let (began, cancelled) = (turned(0, 0.), turned(3, 6.));
    let source = r#"Rect().frame(width: 200, height: 200).onMagnify { emit("page", magnification, ended) }"#;
    let (page, _) = run(source, [200., 200.], &[
        &|_, _| _ = window::take_asked(),
        &|page, _| pinch(page, 30., 60., 0., TouchPhase::Started),
        &|page, _| pinch(page, 40., 80., 0.5, TouchPhase::Moved),
        &|page, _| pinch(page, 40., 80., 0., TouchPhase::Ended),
        &began,
        &cancelled,
        note,
    ]);
    assert_eq!(offers.into_inner(), [
        "pinch false 0 [30.0, 60.0] 0", "pinch false 1 [40.0, 80.0] 0.5", "pinch false 2 [40.0, 80.0] 0",
        "pinch true 0 [30.0, 60.0] 0", "pinch true 3 [30.0, 60.0] 6",
    ]);
    assert_eq!(page, ["page 0.0 false", "page 0.5 false", "page 0.0 true"]);
}

fn right(page: &Page, x: f32, y: f32) {
    let (button, position, modifiers) = (MouseButton::Right, at(x, y), Modifiers::default());
    page.input(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count: 1, first_mouse: false }));
    page.input(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count: 1 }));
}

#[test]
fn a_click_that_closes_a_menu_is_not_told_to_the_window() {
    let source = format!("{HEARS_WINDOW}TextField(\"Name\")");
    let (window, _) = run(&source, [200., 200.], &[
        &|page, _| right(page, 100., 100.),
        &|page, _| assert!(page.shows_menu() || page.has_popup()),
        &|page, _| click(page, 5., 5.),
        &|page, _| assert!(!page.shows_menu() && !page.has_popup()),
        &|page, _| click(page, 5., 5.),
    ]);
    assert_eq!(window, ["window press  true"]);
}

#[test]
fn a_click_that_closes_the_menu_of_a_page_inside_is_not_told_to_the_window() {
    let outer = format!("{HEARS_WINDOW}VStack(spacing: 0) {{ Media(\"one\").frame(width: 200, height: 100); Rect().frame(width: 200, height: 100) }}.frame(width: 200, height: 200)");
    let (window, _) = run(&outer, [200., 200.], &[
        &|page, heard| inside(page, "TextField(\"Name\")", heard),
        &|_, _| (),
        &|page, _| right(page, 100., 50.),
        &|page, _| assert!(page.tree().iter().any(|page| page.shows_menu() || page.has_popup())),
        &|page, _| click(page, 5., 5.),
        &|page, _| assert!(page.tree().iter().all(|page| !page.shows_menu() && !page.has_popup())),
    ]);
    assert_eq!(window, ["window menu  true"]);
}

#[test]
fn an_inner_list_keeps_the_glide_to_its_end() {
    let outer = r#"ScrollView { VStack(spacing: 0) { Media("one").frame(width: 200, height: 100); Rect().frame(width: 200, height: 600) } }.frame(width: 200, height: 200)"#;
    let inner = RefCell::new(None);
    let places = RefCell::new(Vec::new());
    let put: &dyn Fn(&Page, &Heard) = &|page, heard| {
        *inner.borrow_mut() = Some(put_inside(page, "one", "ScrollView { Rect().frame(width: 200, height: 250) }.fillWidth().fillHeight()", heard, "child"));
    };
    let swipe: &dyn Fn(&Page, &Heard) = &|page, _| scroll(page, 100., 50., 0., -50.);
    let end: &dyn Fn(&Page, &Heard) = &|page, _| lift(page, 100., 50.);
    let glide: &dyn Fn(&Page, &Heard) = &|page, _| {
        _ = page.glide([100., 50.], [0., -20.]);
        places.borrow_mut().push([offset_at(inner.borrow().as_ref().unwrap(), 50.), offset(page)]);
    };
    let moved: &dyn Fn(&Page, &Heard) = &|page, _| scroll(page, 100., 102., 0., -50.);
    let mut steps = vec![put, &|_, _| (), swipe, moved, end];
    steps.extend([glide; 3]);
    run(outer, [200., 200.], &steps);
    assert_eq!(places.into_inner(), [[120., 0.], [140., 0.], [150., 0.]]);
}

#[test]
fn a_short_list_that_stretches_in_a_pager_keeps_its_gesture() {
    let source = r#"Pager { ScrollView { Rect().frame(width: 200, height: 100) }.elastic("both").frame(width: 200, height: 200); Rect() }.frame(width: 200, height: 200)"#;
    let places = RefCell::new(Vec::new());
    let turns = [[0., 30.], [0., 30.], [-2., -20.], [-3., -20.], [-3., -20.], [-3., -2.], [-4., -1.], [-6., -1.], [-20., -1.], [-20., 0.]];
    let mut next = 0;
    film(source, [200., 200.], |_, page| {
        page.wait(0.016);
        let Some([dx, dy]) = turns.get(next) else { return false };
        next += 1;
        scroll(page, 100., 100., *dx, *dy);
        places.borrow_mut().extend(loom_bridge::scroll_places(page.0.id, loom_bridge::Point { x: 100., y: 100. }).iter().map(|place| place[0]));
        true
    });
    let places = places.into_inner();
    assert!(places.len() >= turns.len() * 2 && places.iter().all(|&x| x == 0.), "{places:?}");
}

#[test]
fn a_list_that_scrolls_keeps_its_gesture_from_the_pager_until_the_fingers_rest() {
    let source = r#"state page = 0
        Pager(selection: $page) { ScrollView { Rect().frame(width: 200, height: 900) }.frame(width: 200, height: 200); Rect() }.frame(width: 200, height: 200).onChange { emit("turned", newValue) }"#;
    let turn = |page: &Page, [dx, dy]: [f64; 2]| _ = page.scroll([100., 100.], [dx, dy], true, 0);
    let along = |page: &Page, _: &Heard| turn(page, [0., -20.]);
    let sideways = |page: &Page, _: &Heard| turn(page, [-20., 0.]);
    let rest = |page: &Page, _: &Heard| page.wait(1.);
    let s: &dyn Fn(&Page, &Heard) = &sideways;
    assert_eq!(run(source, [200., 200.], &[&along, &along, s, s, s, s, s, s, &rest, &rest]).0, Vec::<String>::new());
    assert_eq!(run(source, [200., 200.], &[&along, &along, &rest, s, s, s, s, s, s, &rest, &rest]).0, ["turned 1"]);
}

#[test]
fn a_list_of_a_page_inside_keeps_its_gesture_from_the_pager_around_it() {
    let source = r#"state page = 0
        Pager(selection: $page) { Media("one").frame(width: 200, height: 200); Rect() }.frame(width: 200, height: 200).onChange { emit("turned", newValue) }"#;
    let turn = |page: &Page, [dx, dy]: [f64; 2]| _ = page.scroll([100., 100.], [dx, dy], true, 0);
    let (heard, _) = run(source, [200., 200.], &[
        &|page, heard| inside(page, "ScrollView { Rect().frame(width: 200, height: 900) }.fillWidth().fillHeight()", heard),
        &|_, _| (),
        &|page, _| turn(page, [0., 20.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| turn(page, [-20., 0.]),
        &|page, _| page.wait(1.),
        &|page, _| page.wait(1.),
    ]);
    assert_eq!(heard, Vec::<String>::new());
}

#[test]
fn a_finger_on_the_glass_keeps_the_outer_list_through_a_pause_and_a_move() {
    let outer = r#"ScrollView { VStack(spacing: 0) { Media("one").frame(width: 200, height: 100); Rect().frame(width: 200, height: 600) } }.frame(width: 200, height: 200)"#;
    let inner = RefCell::new(None);
    let places = RefCell::new(Vec::new());
    let put: &dyn Fn(&Page, &Heard) = &|page, heard| {
        *inner.borrow_mut() = Some(put_inside(page, "one", "ScrollView { Rect().frame(width: 200, height: 900) }.fillWidth().fillHeight()", heard, "child"));
    };
    let down: &dyn Fn(&Page, &Heard) = &|page, _| {
        page.begin_sweep(true, true);
        scroll(page, 100., 150., 0., -10.);
    };
    let moved: &dyn Fn(&Page, &Heard) = &|page, _| {
        page.wait(0.5);
        scroll(page, 100., 50., 0., -50.);
    };
    let told: &dyn Fn(&Page, &Heard) = &|page, _| places.borrow_mut().push([offset_at(inner.borrow().as_ref().unwrap(), 50.), offset(page)]);
    run(outer, [200., 200.], &[put, &|_, _| (), down, moved, told]);
    assert_eq!(places.into_inner(), [[0., 60.]]);
}
