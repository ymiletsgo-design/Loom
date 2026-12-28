#![forbid(unsafe_code)]

use loom_render::{
    Frame,
    list::{BoxShape, Command, DisplayList, Picture, Surface},
    runtime::{Display, RuntimeFrame},
    software::{Bitmap, PaintError, PictureSource, paint_with_pictures},
};

struct LargeTile { width: usize, height: usize }

impl PictureSource for LargeTile {
    fn pixels(&self, _: u32, draw: &mut dyn FnMut(Bitmap<'_>) -> Result<(), PaintError>) -> Result<(), PaintError> {
        let mut pixels = vec![0; self.width * self.height * 4];
        for y in 0..self.height {
            for x in 0..self.width {
                let position = if self.width >= self.height { x } else { y };
                let length = self.width.max(self.height);
                let color = if position < length / 2 { [40, 100, 180, 255] } else { [0; 4] };
                let offset = (y * self.width + x) * 4;
                pixels[offset..offset+4].copy_from_slice(&color);
            }
        }
        draw(Bitmap::new(&pixels, self.width, self.height, self.width * 4).unwrap())
    }
}

fn draw(source: &LargeTile, scale: f32, opacity: f32) -> Vec<u8> {
    let frame = Frame { x: 0., y: 0., width: 16., height: 16. };
    let picture = Picture {
        handle: 7, time: 0., shape: BoxShape { frame, ..Default::default() }, image: frame,
        tint: Some(0xcc4400ff), opacity, grows: 1.,
    };
    let surface = Surface { width: 16., height: 16., scale, effects: true };
    paint_with_pictures(
        surface, DisplayList { commands: &[Command::Picture(0)], pictures: &[picture], ..Default::default() },
        RuntimeFrame { display: &Display::default(), resources: &() }, None, source,
    ).expect("a bounded decoded large tinted still picture must render").bgra().to_vec()
}

#[test]
fn landscape_and_portrait_large_tinted_pictures_keep_alpha_and_replace_rgb() {
    for scale in [1usize, 2] {
        let side = 16 * scale;
        for (width, height) in [(1024, 8), (8, 1024)] {
            let rgba = draw(&LargeTile { width, height }, scale as f32, 1.);
            assert_eq!(rgba.len(), side * side * 4);
            let at = |x: usize, y: usize| rgba.chunks_exact(4).nth(y * side + x).unwrap();
            assert_eq!(at(2 * scale, 2 * scale), &[0, 68, 204, 255]);
            assert_eq!(at(13 * scale, 13 * scale), &[0; 4]);
        }
    }
}

#[test]
fn an_invisible_large_tinted_still_picture_leaves_the_surface_clear() {
    for scale in [1., 2.] {
        assert!(draw(&LargeTile { width: 1024, height: 8 }, scale, 0.).iter().all(|&b| b == 0));
    }
}

#[test]
fn tint_keeps_the_opacity_of_a_large_premultiplied_picture() {
    for scale in [1usize, 2] {
        let pixels = draw(&LargeTile { width: 1024, height: 8 }, scale as f32, 0.5);
        let side = 16 * scale;
        let opaque = pixels.chunks_exact(4).nth(2 * scale * side + 2 * scale).unwrap();
        assert_eq!(opaque, &[0, 34, 102, 128]);
        let clear = pixels.chunks_exact(4).nth(13 * scale * side + 13 * scale).unwrap();
        assert_eq!(clear, &[0; 4]);
    }
}
