#![forbid(unsafe_code)]

use loom_motion::transforms::Matrix;
use loom_render::{
    Frame,
    list::Surface,
    runtime::{Bindings, Display},
    scene_drawing::SceneDrawing,
    software::paint,
};
use loom_runtime::display::{Command, Effect, Scene, Shell, Step};

struct Resources;
impl Bindings for Resources {}

fn draw(matrix: Option<Matrix>, scale: f32) -> Vec<u8> {
    let viewport = Frame { x: 0., y: 0., width: 64., height: 56. };
    let frame = Frame { x: 16., y: 16., width: 32., height: 24. };
    let fill = Step::Fill {
        shell: Shell { frame, radii: [0.; 4], smooth: false },
        color: [0.2, 0.5, 0.8, 1.],
    };
    let mut scene = Scene::default();
    let mut steps = Vec::new();
    if let Some(matrix) = matrix {
        scene.matrices.push(matrix);
        steps.push(Step::Group {
            effect: Effect::Project { matrix: 0, anchor: [32., 28.] },
            end: 2,
        });
    }
    steps.push(fill);
    scene.commands = steps.into_iter().map(|step| Command {
        element: 0, instance: 0, step
    }).collect();
    let display = Display::default();
    let drawing = SceneDrawing::new(&scene, viewport, &Resources, &display).unwrap();
    let surface = Surface { width: 64., height: 56., scale, effects: true };
    paint(surface, drawing.list(), &drawing.content).unwrap().bgra().to_vec()
}

#[test]
fn an_identity_projection_is_pixel_identical_to_the_unprojected_view() {
    for scale in [1., 2.] {
        assert_eq!(draw(Some(Matrix::IDENTITY), scale), draw(None, scale));
    }
}

#[test]
fn a_perspective_turn_keeps_the_view_and_changes_its_footprint() {
    let (sine, cosine) = (35_f64.to_radians()).sin_cos();
    let turn = Matrix([
        cosine, 0., -sine, sine / 400.,
        0., 1., 0., 0.,
        sine, 0., cosine, -cosine / 400.,
        0., 0., 0., 1.,
    ]);
    for scale in [1., 2.] {
        let plain = draw(None, scale);
        let projected = draw(Some(turn), scale);
        assert_eq!(plain.len(), projected.len());
        assert_ne!(plain, projected);
        assert!(projected.chunks_exact(4).any(|p| p[3] == 255));
        assert!(projected.chunks_exact(4).any(|p| p[3] == 0));
        let opaque = |pixels: &[u8]| pixels.chunks_exact(4).filter(|p| p[3] == 255).count();
        assert!(opaque(&projected) < opaque(&plain));
    }
}
