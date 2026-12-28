#![forbid(unsafe_code)]

use loom_render::{
    Frame,
    list::{BoxShape, Command, DisplayList, Shadow, Surface},
    runtime::Display,
    software::paint,
};

fn inset(scale: f32, spread: f32, offset: [f32; 2], blur: f32, color: u32) -> Vec<u8> {
    let shape = BoxShape {
        frame: Frame { x: 4., y: 4., width: 16., height: 16. },
        radii: [0.; 4],
        smooth: false,
    };
    let shadows = [Shadow { shape, offset, blur, spread, inset: true, color }];
    let commands = [Command::Shadow(0)];
    let surface = Surface { width: 24., height: 24., scale, effects: true };
    paint(surface, DisplayList { commands: &commands, shadows: &shadows, ..Default::default() }, &Display::default())
        .expect("an ordinary inset shadow must be drawable without a window").bgra().to_vec()
}

#[test]
fn sharp_inset_spread_is_inside_only_and_keeps_the_centre_clear() {
    for scale in [1usize, 2] {
        let pixels = inset(scale as f32, 2., [0., 0.], 0., 0x0044ccff);
        let at = |x: usize, y: usize| pixels.chunks_exact(4).nth(y * 24 * scale + x).unwrap();
        assert_eq!(at(4 * scale, 12 * scale), &[204, 68, 0, 255]);
        assert_eq!(at(19 * scale, 12 * scale), &[204, 68, 0, 255]);
        assert_eq!(at(12 * scale, 12 * scale), &[0; 4]);
        assert_eq!(at(3 * scale, 12 * scale), &[0; 4]);
        assert_eq!(at(20 * scale, 12 * scale), &[0; 4]);
    }
}

#[test]
fn clear_inset_shadow_leaves_the_picture_clear() {
    for scale in [1., 2.] {
        assert!(inset(scale, 3., [2., -1.], 2., 0).iter().all(|&v| v == 0));
    }
}
