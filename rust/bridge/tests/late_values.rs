#![forbid(unsafe_code)]

use loom_compiler::{Options, libraries::Libraries};
use loom_runtime::access::AccessHost;
use loom_runtime::display::{Grid, HostWallpaper};
use loom_runtime::layout::box_model::Size;
use loom_runtime::layout::engine::TextAnswer;
use loom_runtime::layout::page::{TextHost, TextItem};
use loom_runtime::layout::tree::Kind;
use loom_runtime::model::{SlotId, Trust};
use loom_runtime::page::{HostPlacement, LoopPause, Page, Surface};
use loom_runtime::session::{Event, Input};

struct Letters;

impl AccessHost for Letters {}

impl TextHost for Letters {
    fn text(&mut self, item: TextItem<'_>, width: f64) -> TextAnswer {
        let ideal = item.text.chars().count() as f64 * 9.5;
        let lines = (ideal / width.max(9.5)).ceil().max(1.);
        TextAnswer { size: Size { width: ideal.min(width).ceil(), height: lines * 16. }, reusable: true }
    }

    fn image(&mut self, name: &str) -> Size {
        if name == "next" { Size { width: 7., height: 12. } } else { Size { width: 24., height: 24. } }
    }
}

const ROWS: &str = r#"
state value = ""
state loading = true
state pending = false
component Trailing(pending = false) {
    ZStack(alignment: .trailing) {
        HStack(spacing: 0) { content }.opacity(pending ? 0 : 1).keyframes(opacity: pending ? [1, 1, 0] : [], times: [0, 0.625, 1], duration: 0.4)
        if pending { Rect().frame(width: 16, height: 16) }
    }
}
component Line(id, title, value, loading = false) {
    HStack(spacing: 0) {
        Image("icon").mask("thumb").padding(top: 2, trailing: 10)
        Text(title).padding(bottom: 1)
        Spacer()
        Trailing(pending: pending && id == "first") {
            if loading {
                Rect().cornerRadius(6).frame(width: 32, height: 13).margin(leading: 16)
            } else {
                Text(value).padding(bottom: 1).textAlign(.trailing).padding(leading: 16, top: 3, bottom: 3).id(id + ".value")
            }
            Image("next").flipsForRightToLeft().padding(leading: 6)
        }
    }.padding(h: 14).frame(minHeight: 42).fillWidth().mask("row").onTap { emit("open", id) }.id(id)
}
component Lines() {
    Line(id: "first", title: "Two-Step Verification", value: value, loading: loading)
    Divider().padding(leading: 48, trailing: 14)
    Line(id: "second", title: "Passcode Lock", value: "Off")
    Divider().padding(leading: 48, trailing: 14)
    Line(id: "third", title: "Blocked Users", value: "213")
}
component Card() {
    VStack(spacing: 0) {
        VStack(spacing: 0) { content; Spacer().frame(height: 1) }.background(.card).cornerRadius(10).clip().fillWidth()
    }.padding(h: 20)
}
"#;

const PLACES: [(&str, &str); 4] = [
    ("card", "Card { Lines() }"),
    ("scroll", "ScrollView { Card { Lines() } }.fillHeight()"),
    ("lazy list", "ScrollView { LazyVStack(spacing: 0) { Card { Lines() }; for i in range(40) { Text(\"row\").frame(height: 30) } } }.fillHeight()"),
    ("list row", "ScrollView { List(spacing: 0) { for i in range(40) key i { if i == 0 { Card { Lines() } } else { Text(\"row\").frame(height: 30) } } } }.fillHeight()"),
];

#[derive(Clone, Copy, Debug, PartialEq)]
struct Data {
    value: &'static str,
    loading: bool,
    pending: bool,
}

const fn data(value: &'static str, loading: bool) -> Data {
    Data { value, loading, pending: false }
}

struct Screen {
    page: Box<Page<'static>>,
    host: Letters,
}

impl Screen {
    fn open(place: &str) -> Self {
        let options = Options {
            trust: loom_compiler::Trust::App,
            prelude: None,
            libraries: &Libraries::standard(),
            resolver: None,
            source_id: None,
            lints: false,
            pixels: false,
        };
        let bytes = loom_compiler::compile(&format!("{ROWS}{place}"), &options).unwrap().document.encoded().unwrap();
        let mut host = Letters;
        let page = Page::prepare_hosted(
            &bytes,
            Trust::App,
            &[],
            None,
            &[],
            Default::default(),
            Surface::default(),
            None,
            vec![],
            (HostWallpaper::Plain, 0),
            true,
            false,
            false,
            LoopPause::FollowWindow,
            &mut host,
        )
        .unwrap();
        Self { page, host }
    }

    fn place(&mut self) {
        let surface = Surface {
            viewport: Size { width: 460., height: 600. },
            grid: Grid { factor: 1., backing: 2. },
            ..Surface::default()
        };
        let options = HostPlacement {
            curve: None,
            heights: vec![],
            holds_hidden_pages: false,
            resize: false,
            reflow: false,
            margin: 250.,
            least_pass_limit: 16_384,
            measures_per_view: 64,
            fractional: false,
        };
        self.page.place_host_frames(&mut self.host, surface, options, &[], vec![], (false, 0, None)).unwrap();
    }

    fn set(&mut self, data: Data) {
        let events = [
            Event::Set(SlotId(0), Input::Text(data.value)),
            Event::Set(SlotId(1), Input::Bool(data.loading)),
            Event::Set(SlotId(2), Input::Bool(data.pending)),
        ];
        self.page.with_session(|session| session.step(&events)).unwrap();
    }

    fn frames(&self) -> Vec<(Kind, [f64; 4])> {
        let layout = self.page.snapshot().unwrap().layout;
        let tree = &layout.layout.tree;
        let mut frames = vec![];
        let mut left = vec![layout.root()];
        while let Some(e) = left.pop() {
            let node = tree.n(e);
            frames.push((node.kind, [node.frame.x, node.frame.y, node.frame.width, node.frame.height]));
            left.extend(tree.children(e).iter().rev());
        }
        frames
    }
}

#[test]
fn a_row_whose_value_arrives_late_stands_like_one_that_had_it_at_once() {
    let steps = [
        data("", true),
        data("", false),
        data("On", false),
        data("On", true),
        data("A much longer value", false),
        data("Off", false),
        data("", false),
        Data { value: "On", loading: false, pending: true },
        data("On", false),
        data("No", false),
    ];
    let mut wrong = vec![];
    for (name, place) in PLACES {
        let fresh = steps.map(|step| {
            let mut screen = Screen::open(place);
            screen.set(step);
            screen.place();
            screen.frames()
        });
        for first in 0..steps.len() {
            for second in 0..steps.len() {
                let mut screen = Screen::open(place);
                for (at, step) in [first, second].into_iter().enumerate() {
                    screen.set(steps[step]);
                    screen.place();
                    if screen.frames() != fresh[step] {
                        wrong.push((name, [first, second], at));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} wrong, first {:?}", wrong.len(), &wrong[..wrong.len().min(12)]);
}
