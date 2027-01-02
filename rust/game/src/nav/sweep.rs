use super::shape::{NavShape, NavShapeKind};

pub(super) type Interval = (f64, f64);

pub(super) struct Sweep {
    pub start: [f64; 2],
    pub delta: [f64; 2],
    middle: [f64; 2],
    reach: [f64; 2],
    radius: f64,
}

struct Local {
    x: f64,
    z: f64,
    dx: f64,
    dz: f64,
}

impl Local {
    fn disk(&self, offset_x: f64, offset_z: f64, radius: f64) -> Option<Interval> {
        let (x, z) = (self.x + offset_x, self.z + offset_z);
        let square = self.dx * self.dx + self.dz * self.dz;
        let cross = x * self.dz - z * self.dx;
        let discriminant = radius * radius * square - cross * cross;
        if discriminant.is_nan() || discriminant <= 0.0 {
            return None;
        }
        let (projection, span) = (-(x * self.dx + z * self.dz), discriminant.sqrt());
        let interval = (f64::max(0.0, (projection - span) / square), f64::min(1.0, (projection + span) / square));
        (interval.0 < interval.1).then_some(interval)
    }

    fn rectangle(&self, width: f64, depth: f64, opens: bool) -> Option<Interval> {
        clip((0.0, 1.0), self.x, self.dx, width, opens).and_then(|part| clip(part, self.z, self.dz, depth, opens))
    }
}

#[inline(always)]
fn clip(part: Interval, position: f64, delta: f64, extent: f64, opens: bool) -> Option<Interval> {
    if delta == 0.0 {
        let is_inside = position.abs() < extent || opens && position.abs() == extent;
        return is_inside.then_some(part);
    }
    let (a, b) = ((-extent - position) / delta, (extent - position) / delta);
    let (low, high) = (part.0.max(a.min(b)), part.1.min(a.max(b)));
    (low < high).then_some((low, high))
}

fn join(a: Option<Interval>, b: Option<Interval>) -> Option<Interval> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        _ => a.or(b),
    }
}

impl Sweep {
    pub fn new(start: [f64; 2], delta: [f64; 2], radius: f64) -> Self {
        Self {
            start,
            delta,
            middle: [start[0] + delta[0] * 0.5, start[1] + delta[1] * 0.5],
            reach: [delta[0].abs() * 0.5 + radius, delta[1].abs() * 0.5 + radius],
            radius,
        }
    }

    #[inline(always)]
    pub fn is_near(&self, shape: &NavShape) -> bool {
        let gap_x = (f64::from(shape.x) - self.middle[0]).abs() - self.reach[0];
        let gap_z = (f64::from(shape.z) - self.middle[1]).abs() - self.reach[1];
        !((gap_x > f64::from(shape.extent_x) * 1.001) | (gap_z > f64::from(shape.extent_z) * 1.001))
    }

    fn local(&self, shape: &NavShape) -> Local {
        let (x, z) = (self.start[0] - f64::from(shape.x), self.start[1] - f64::from(shape.z));
        let [dx, dz] = self.delta;
        if shape.kind == NavShapeKind::Circle {
            return Local { x, z, dx, dz };
        }
        let (cosine, sine) = (f64::from(shape.cosine), f64::from(shape.sine));
        Local {
            x: x * cosine - z * sine,
            z: x * sine + z * cosine,
            dx: dx * cosine - dz * sine,
            dz: dx * sine + dz * cosine,
        }
    }

    pub fn inside(&self, shape: &NavShape) -> Option<Interval> {
        let (width, depth) = (f64::from(shape.half_width) - self.radius, f64::from(shape.half_depth) - self.radius);
        if shape.kind == NavShapeKind::Circle {
            return if width > 0.0 { self.local(shape).disk(0.0, 0.0, width) } else { None };
        }
        if width < 0.0 || depth < 0.0 {
            return None;
        }
        self.local(shape).rectangle(width, depth, true)
    }

    #[inline]
    pub fn is_blocked_by(&self, shape: &NavShape) -> bool {
        self.is_near(shape) && self.is_hit(shape)
    }

    pub fn is_hit(&self, shape: &NavShape) -> bool {
        let (local, radius) = (self.local(shape), self.radius);
        let (width, depth) = (f64::from(shape.half_width), f64::from(shape.half_depth));
        if shape.kind == NavShapeKind::Circle {
            return local.disk(0.0, 0.0, width + radius).is_some();
        }
        if radius == 0.0 {
            return local.rectangle(width, depth, false).is_some();
        }
        local.rectangle(width + radius, depth + radius, false).is_some()
            && (local.rectangle(width + radius, depth, false).is_some()
                || local.rectangle(width, depth + radius, false).is_some()
                || [(-width, -depth), (-width, depth), (width, -depth), (width, depth)]
                    .into_iter()
                    .any(|(x, z)| local.disk(x, z, radius).is_some()))
    }

    pub fn hit(&self, shape: &NavShape) -> Option<Interval> {
        let (local, radius) = (self.local(shape), self.radius);
        let (width, depth) = (f64::from(shape.half_width), f64::from(shape.half_depth));
        if shape.kind == NavShapeKind::Circle {
            return local.disk(0.0, 0.0, width + radius);
        }
        if radius == 0.0 {
            return local.rectangle(width, depth, false);
        }
        let bounds = local.rectangle(width + radius, depth + radius, false)?;
        let sides = join(local.rectangle(width + radius, depth, false), local.rectangle(width, depth + radius, false));
        if sides == Some(bounds) {
            return sides;
        }
        let near = join(local.disk(-width, -depth, radius), local.disk(-width, depth, radius));
        let far = join(local.disk(width, -depth, radius), local.disk(width, depth, radius));
        join(sides, join(near, far))
    }
}

pub(super) fn are_covered(obstacles: &mut [Interval], openings: &mut [Interval]) -> bool {
    obstacles.sort_by(|a, b| a.0.total_cmp(&b.0));
    openings.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut covered, mut next) = (0.0f64, 0);
    for (low, high) in obstacles {
        covered = covered.max(*low);
        while covered < *high {
            match openings.get(next) {
                Some(opening) if opening.0 <= covered => covered = covered.max(opening.1),
                _ => return false,
            }
            next += 1;
        }
    }
    true
}
