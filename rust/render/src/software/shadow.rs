//! `Command::Shadow`: the shadow of a box. As in the window, it is the box
//! (moved by the offset, grown by the spread, with its corners) filled with
//! the colour and blurred by a Gaussian whose sigma is the blur in points.

use super::{PaintError, Painter, corners};
use crate::{
    Frame,
    geometry::{Affine, Edges},
    list::{Error, Shadow},
    picture_layer::{CornerClip, PictureLayer},
};
use loom_pixels::{Area, Blur, Place, Round, blur, bytes, floats, polygon_coverage, round_coverage};

impl Painter<'_> {
    pub(super) fn box_shadow(&self, image: &mut PictureLayer, shadow: Shadow, clip: Edges) -> Result<(), PaintError> {
        if shadow.inset {
            return self.inset_shadow(image, shadow, clip);
        }
        let [r, g, b, a] = shadow.color.to_be_bytes().map(|v| f32::from(v) / 255.);
        if !(a > 0.) || !clip.positive() {
            return Ok(());
        }
        let (spread, [dx, dy]) = (f64::from(shadow.spread), shadow.offset.map(f64::from));
        let frame = Frame {
            x: shadow.shape.frame.x + dx - spread,
            y: shadow.shape.frame.y + dy - spread,
            width: shadow.shape.frame.width + 2. * spread,
            height: shadow.shape.frame.height + 2. * spread,
        };
        if !(frame.width > 0. && frame.height > 0.) {
            return Ok(());
        }
        let radii = shadow
            .shape
            .radii
            .map(|v| if v > 0. { (f64::from(v) + spread).max(0.) } else { 0. });
        let color = [b * a, g * a, r * a, a];
        let mut layer = image.empty();
        if radii == [radii[0]; 4] {
            let outer = CornerClip {
                frame,
                radius: radii[0],
                corners: [radii[0] > 0.; 4],
                smooth: shadow.shape.smooth,
            };
            let device = Affine {
                a: self.scale,
                d: self.scale,
                ..Affine::IDENTITY
            };
            layer.fill_round(outer, None, device, color)?;
        } else {
            let scaled = Frame {
                x: frame.x * self.scale,
                y: frame.y * self.scale,
                width: frame.width * self.scale,
                height: frame.height * self.scale,
            };
            let middle = [scaled.x + scaled.width / 2., scaled.y + scaled.height / 2.];
            let limit = scaled.width.min(scaled.height) / 2.;
            let whole = layer.area().clone();
            let lo_x = (scaled.x.floor() as i64 - 1).clamp(whole.columns.start, whole.columns.end);
            let hi_x = ((scaled.x + scaled.width).ceil() as i64 + 1).clamp(lo_x, whole.columns.end);
            let lo_y = (scaled.y.floor() as i64 - 1).clamp(whole.rows.start, whole.rows.end);
            let hi_y = ((scaled.y + scaled.height).ceil() as i64 + 1).clamp(lo_y, whole.rows.end);
            let mx = ((middle[0] - 0.5).ceil() as i64).clamp(lo_x, hi_x);
            let my = ((middle[1] - 0.5).ceil() as i64).clamp(lo_y, hi_y);
            let inverse = Place { a: 1., b: 0., c: 0., d: 1., tx: 0., ty: 0. };
            let [tl, tr, br, bl] = radii.map(|v| (v * self.scale).min(limit));
            for (left, right, top, bottom, radius) in [
                (lo_x, mx, lo_y, my, tl),
                (mx, hi_x, lo_y, my, tr),
                (lo_x, mx, my, hi_y, bl),
                (mx, hi_x, my, hi_y, br),
            ] {
                if left >= right || top >= bottom {
                    continue;
                }
                let area = Area { columns: left..right, rows: top..bottom };
                let outer = Round {
                    middle,
                    size: [scaled.width, scaled.height],
                    radius,
                    corners: [radius > 0.; 4],
                    unit: 1.,
                    continuous: shadow.shape.smooth,
                };
                layer.ink().canvas_mut().fill(color, &round_coverage(&area, &inverse, &outer, None));
            }
        }
        if shadow.blur > 0. {
            let area = layer.area().clone();
            let (width, height) = (
                (area.columns.end - area.columns.start) as usize,
                (area.rows.end - area.rows.start) as usize,
            );
            let mut pixels = floats(layer.bgra(), width, height, width * 4).ok_or(Error::Geometry)?;
            let look = Blur {
                radius: shadow.blur,
                radius_y: shadow.blur,
                within: None,
                extends_edges: false,
                linear_light: false,
                size: [width as f64 / self.scale, height as f64 / self.scale],
                scale: self.scale,
            };
            if !blur(&mut pixels, width, height, &look) {
                return Err(Error::Geometry.into());
            }
            let soft = bytes(&pixels);
            let source = loom_pixels::Image::new(&soft, width, height, width * 4).ok_or(Error::Geometry)?;
            let whole = Frame {
                x: area.columns.start as f64,
                y: area.rows.start as f64,
                width: width as f64,
                height: height as f64,
            };
            let mut blurred = image.empty();
            blurred.draw_pixels(source, whole, Affine::IDENTITY, true, None, None)?;
            layer = blurred;
        }
        let area = layer.area().clone();
        let whole = Edges {
            left: area.columns.start as f64,
            top: area.rows.start as f64,
            right: area.columns.end as f64,
            bottom: area.rows.end as f64,
        };
        if clip.intersect(whole) != whole {
            let coverage = polygon_coverage(&[corners(clip.intersect(whole))], false, layer.area());
            layer.ink().canvas_mut().keep(&coverage);
        }
        image.composite(&layer, 1.)?;
        Ok(())
    }

    fn inset_shadow(&self, image: &mut PictureLayer, shadow: Shadow, clip: Edges) -> Result<(), PaintError> {
        if shadow.color & 255 == 0 || !clip.positive() {
            return Ok(());
        }
        let area = image.area();
        let whole = Edges {
            left: area.columns.start as f64,
            top: area.rows.start as f64,
            right: area.columns.end as f64,
            bottom: area.rows.end as f64,
        };
        let visible = clip.intersect(whole).intersect(Edges::frame(shadow.shape.frame).device(self.scale, false));
        if !visible.positive() {
            return Ok(());
        }
        let mut body = PictureLayer::covering(visible.points(1.))?;
        let upright = Shadow { inset: false, offset: [0.; 2], blur: 0., spread: 0., ..shadow };
        self.box_shadow(&mut body, upright, clip)?;
        let spread = f64::from(shadow.spread);
        let mut hole = shadow.shape;
        hole.frame.x += f64::from(shadow.offset[0]) + spread;
        hole.frame.y += f64::from(shadow.offset[1]) + spread;
        hole.frame.width -= 2. * spread;
        hole.frame.height -= 2. * spread;
        let grow = -shadow.spread;
        hole.radii = hole.radii.map(|radius| {
            let factor = if grow > 0. && radius < grow {
                1. + (radius / grow - 1.).powi(3)
            } else {
                1.
            };
            (radius + grow * factor).max(0.)
        });
        if hole.frame.width <= 0. || hole.frame.height <= 0. {
            image.composite(&body, 1.)?;
            return Ok(());
        }
        let area = body.area().clone();
        let pad = (6. * f64::from(shadow.blur) * self.scale).ceil() + 2.;
        let bounds = Frame {
            x: area.columns.start as f64 - pad,
            y: area.rows.start as f64 - pad,
            width: (area.columns.end - area.columns.start) as f64 + 2. * pad,
            height: (area.rows.end - area.rows.start) as f64 + 2. * pad,
        };
        let mut stencil = PictureLayer::covering(bounds)?;
        self.box_shadow(&mut stencil, Shadow {
            shape: hole,
            blur: shadow.blur,
            color: 0xffffffff,
            ..upright
        }, Edges::frame(bounds))?;
        let mask_area = stencil.area();
        let mask_width = (mask_area.columns.end - mask_area.columns.start) as usize;
        let width = (area.columns.end - area.columns.start) as usize;
        let height = (area.rows.end - area.rows.start) as usize;
        let x = (area.columns.start - mask_area.columns.start) as usize;
        let y = (area.rows.start - mask_area.rows.start) as usize;
        let mut pixels = body.bgra().to_vec();
        for (row, line) in pixels.chunks_exact_mut(width * 4).enumerate() {
            let start = ((y + row) * mask_width + x) * 4;
            let alpha = &stencil.bgra()[start..start + width * 4];
            for (pixel, mask) in line.chunks_exact_mut(4).zip(alpha.chunks_exact(4)) {
                let remain = 255 - u16::from(mask[3]);
                for channel in pixel {
                    *channel = ((u16::from(*channel) * remain + 127) / 255) as u8;
                }
            }
        }
        let source = loom_pixels::Image::new(&pixels, width, height, width * 4).ok_or(Error::Geometry)?;
        let mut shown = body.empty();
        shown.draw_pixels(source, Frame {
            x: area.columns.start as f64,
            y: area.rows.start as f64,
            width: width as f64,
            height: height as f64,
        }, Affine::IDENTITY, true, None, None)?;
        image.composite(&shown, 1.)?;
        Ok(())
    }
}
