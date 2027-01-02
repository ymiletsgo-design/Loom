use super::{
    lookup::Lookup,
    polygon::{Polygons, flat_distance_squared},
    table::{Entries, Table},
};
use crate::{
    Point3,
    number::{max, min},
};
use std::ops::Range;

const MAX_PAIR_CHECKS: usize = 1 << 24;
const DIRECTIONS: u16 = 256;
const ANY: u16 = DIRECTIONS * 2;
const SHORTEST: f32 = 8.0;
const CROWD: usize = 4;
const ERROR: f32 = 2e-6;
const SWEEP_MIN: usize = 64;
const SECTORS: usize = 32;
const SECTOR_SHIFT: u16 = 3;

#[derive(Clone, Copy, Default)]
pub(super) struct Link {
    pub middle: Point3,
    pub target: u32,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Ends {
    pub left: Point3,
    pub right: Point3,
    pub source: u32,
}

pub(super) struct Links {
    first: Vec<u32>,
    pub links: Vec<Link>,
    pub ends: Vec<Ends>,
    pub components: Vec<u16>,
}

struct Portal {
    left: Point3,
    right: Point3,
    source: u32,
    target: u32,
}

#[derive(Clone, Copy, Default)]
struct Tag {
    direction: u16,
    polygon: u16,
    column: u16,
    row: u16,
}

#[derive(Clone, Copy)]
struct Projected {
    lo: f32,
    hi: f32,
    prefix_hi: f32,
    place: u32,
}

struct Edges<'a> {
    polygons: &'a Polygons,
    slots: Vec<u32>,
    tags: Vec<Tag>,
    boxes: Vec<[f32; 4]>,
    entries: Entries,
    weld: f32,
    weld_limit: f32,
    reach: Option<u16>,
}

fn sector_normal(sector: usize) -> [f32; 2] {
    let mid = (sector as f32 + 0.5) * f32::from(1u16 << SECTOR_SHIFT);
    let turn = mid * (2.0 / f32::from(DIRECTIONS)) - 1.0;
    let dx = 1.0 - turn.abs();
    let dz = turn;
    let inv = 1.0 / (dx * dx + dz * dz).sqrt();
    [-dz * inv, dx * inv]
}

fn directions_of(polygons: &Polygons, weld: f32) -> (Vec<u16>, f32) {
    let mut widest = 0.0f32;
    let steps = polygons.xs.iter().zip(&polygons.xs[1..]).zip(polygons.zs.iter().zip(&polygons.zs[1..]));
    let direction_of = |((ax, bx), (az, bz))| {
        let (dx, dz): (f32, f32) = (bx - ax, bz - az);
        let length = (dx * dx + dz * dz).sqrt();
        if length <= weld * SHORTEST || length <= 1e-15 {
            return ANY;
        }
        widest = widest.max(weld / length);
        let slope = dz / (dx.abs() + dz.abs());
        let turn = if dx < 0.0 { -slope } else { slope };
        ((turn + 1.0) * (0.5 * f32::from(DIRECTIONS))) as u16 % DIRECTIONS
    };
    (steps.map(direction_of).collect(), widest)
}

fn sorted(slots: &[u32], directions: &[u16]) -> Vec<u32> {
    let mut starts = [0u32; ANY as usize + 1];
    for slot in slots {
        starts[usize::from(directions[*slot as usize])] += 1;
    }
    let mut total = 0;
    for start in &mut starts {
        total += std::mem::replace(start, total);
    }
    let mut sorted = vec![0; slots.len()];
    for slot in slots {
        let next = &mut starts[usize::from(directions[*slot as usize])];
        sorted[*next as usize] = *slot;
        *next += 1;
    }
    sorted
}

#[inline(always)]
fn project_edge(
    ax: f32,
    az: f32,
    bx: f32,
    bz: f32,
    cx: f32,
    cz: f32,
    normal: [f32; 2],
    weld_pad: f32,
) -> (f32, f32) {
    let (rax, raz) = (ax - cx, az - cz);
    let (rbx, rbz) = (bx - cx, bz - cz);
    let pa = rax * normal[0] + raz * normal[1];
    let pb = rbx * normal[0] + rbz * normal[1];
    let scale = rax.abs() + raz.abs() + rbx.abs() + rbz.abs();
    let pad = weld_pad + scale * 2e-5;
    (pa.min(pb) - pad, pa.max(pb) + pad)
}

#[derive(Default)]
struct SweepState {
    normals: [[f32; 2]; SECTORS],
    ready: bool,
    scratch: Vec<Projected>,
}

impl SweepState {
    fn ensure_normals(&mut self) {
        if !self.ready {
            self.normals = std::array::from_fn(sector_normal);
            self.ready = true;
        }
    }
}

impl<'a> Edges<'a> {
    fn new(polygons: &'a Polygons, table: &Table, weld: f32, is_crowded: bool) -> Self {
        let [left, right] = table.columns_of(&polygons.xs, weld);
        let [top, bottom] = table.rows_of(&polygons.zs, weld);
        let mut slots = Vec::with_capacity(polygons.xs.len());
        for shape in &polygons.shapes {
            slots.extend(shape.first..shape.first + shape.count);
        }
        let (directions, widest) = if is_crowded { directions_of(polygons, weld) } else { (Vec::new(), 0.0) };
        if is_crowded {
            slots = sorted(&slots, &directions);
        }
        let tag = |slot: &u32| {
            let slot = *slot as usize;
            let direction = if is_crowded { directions[slot] } else { 0 };
            Tag { direction, polygon: polygons.owners[slot], column: left[slot], row: top[slot] }
        };
        let tags = slots.iter().map(tag).collect();
        let boxed = |slot: &u32| {
            let slot = *slot as usize;
            let ends = |values: &[f32]| values[slot..].first_chunk().copied().unwrap_or([0.0; 2]);
            let ([ax, bx], [az, bz]) = (ends(&polygons.xs), ends(&polygons.zs));
            [ax.min(bx), az.min(bz), -ax.max(bx), -az.max(bz)]
        };
        let spans = slots.iter().map(|slot| {
            let slot = *slot as usize;
            [left[slot], top[slot], right[slot], bottom[slot]]
        });
        let entries = table.sort(spans);
        let boxes = entries.items.iter().map(|item| boxed(&slots[usize::from(*item)])).collect();
        let reach = is_crowded.then_some((widest * 2.1 * 0.5 * f32::from(DIRECTIONS)) as u16 + 2);
        Self { polygons, slots, tags, boxes, entries, weld, weld_limit: weld * 1.0001, reach }
    }

    #[inline(always)]
    fn ends(&self, slot: u32) -> [Point3; 2] {
        [self.polygons.corner(slot as usize), self.polygons.corner(slot as usize + 1)]
    }

    #[inline(always)]
    fn cell(&self, cell: usize) -> (&[u16], &[[f32; 4]]) {
        let range = self.entries.first[cell] as usize..self.entries.first[cell + 1] as usize;
        (&self.entries.items[range.clone()], &self.boxes[range])
    }

    #[inline(always)]
    fn note(&self, one: u16, two: u16, corner: [u16; 2], pairs: &mut Vec<u64>) {
        let (one, two) = (usize::from(one), usize::from(two));
        if self.tags[one].meets(self.tags[two], corner) {
            let (one, two) = (self.slots[one], self.slots[two]);
            pairs.push(u64::from(one.min(two)) << 32 | u64::from(one.max(two)));
        }
    }

    #[inline(never)]
    fn collect_sweep(
        &self,
        items: &[u16],
        boxes: &[[f32; 4]],
        tight: usize,
        reach: u16,
        corner: [u16; 2],
        center: [f32; 2],
        pairs: &mut Vec<u64>,
        sweep: &mut SweepState,
    ) {
        let count = items.len();
        let weld_limit = self.weld_limit;
        let [cx, cz] = center;
        let weld_pad = self.weld * 1.01 + 1e-5;
        let mut ranges = [0usize; SECTORS + 1];
        for place in 0..tight {
            let dir = self.tags[usize::from(items[place])].direction;
            ranges[(dir >> SECTOR_SHIFT) as usize + 1] += 1;
        }
        for sector in 0..SECTORS {
            ranges[sector + 1] += ranges[sector];
        }
        sweep.ensure_normals();
        let normals = &sweep.normals;
        let scratch = &mut sweep.scratch;
        scratch.clear();
        scratch.reserve(tight);
        let xs = &self.polygons.xs;
        let zs = &self.polygons.zs;
        for sector in 0..SECTORS {
            let start = ranges[sector];
            let end = ranges[sector + 1];
            if start == end {
                continue;
            }
            let normal = normals[sector];
            for place in start..end {
                let slot = self.slots[usize::from(items[place])] as usize;
                let (lo, hi) = project_edge(
                    xs[slot],
                    zs[slot],
                    xs[slot + 1],
                    zs[slot + 1],
                    cx,
                    cz,
                    normal,
                    weld_pad,
                );
                scratch.push(Projected { lo, hi, prefix_hi: hi, place: place as u32 });
            }
            let slice = &mut scratch[start..end];
            slice.sort_unstable_by(|a, b| a.lo.total_cmp(&b.lo));
            let mut max_hi = slice[0].hi;
            for entry in slice.iter_mut() {
                max_hi = max_hi.max(entry.hi);
                entry.prefix_hi = max_hi;
            }
        }
        let sector_width = 1u16 << SECTOR_SHIFT;
        let step = ((reach + sector_width - 1) / sector_width) as usize;
        for sector in 0..SECTORS {
            let start = ranges[sector];
            let end = ranges[sector + 1];
            if start == end {
                continue;
            }
            let own = &scratch[start..end];
            for i in 0..own.len() {
                let one = own[i];
                let one_place = one.place as usize;
                let one_box = &boxes[one_place];
                let one_item = items[one_place];
                let one_tag = self.tags[usize::from(one_item)];
                for j in i + 1..own.len() {
                    let two = own[j];
                    if two.lo > one.hi {
                        break;
                    }
                    let two_place = two.place as usize;
                    let two_item = items[two_place];
                    let two_tag = self.tags[usize::from(two_item)];
                    if two_tag.direction.abs_diff(one_tag.direction) <= reach
                        && one_tag.meets(two_tag, corner)
                        && touches(one_box, &boxes[two_place], weld_limit)
                    {
                        let (a, b) = (self.slots[usize::from(one_item)], self.slots[usize::from(two_item)]);
                        pairs.push(u64::from(a.min(b)) << 32 | u64::from(a.max(b)));
                    }
                }
            }
            for offset in 1..=step.min(SECTORS / 2) {
                let other_sector = (sector + offset) % SECTORS;
                if offset * 2 == SECTORS && other_sector < sector {
                    continue;
                }
                let o_start = ranges[other_sector];
                let o_end = ranges[other_sector + 1];
                if o_start == o_end {
                    continue;
                }
                let other = &scratch[o_start..o_end];
                let normal = normals[other_sector];
                for i in 0..own.len() {
                    let one_place = own[i].place as usize;
                    let one_item = items[one_place];
                    let one_tag = self.tags[usize::from(one_item)];
                    let slot = self.slots[usize::from(one_item)] as usize;
                    let (q_lo, q_hi) = project_edge(
                        xs[slot],
                        zs[slot],
                        xs[slot + 1],
                        zs[slot + 1],
                        cx,
                        cz,
                        normal,
                        weld_pad,
                    );
                    let first = other.partition_point(|entry| entry.prefix_hi < q_lo);
                    let one_box = &boxes[one_place];
                    for two in &other[first..] {
                        if two.lo > q_hi {
                            break;
                        }
                        if two.hi < q_lo {
                            continue;
                        }
                        let two_place = two.place as usize;
                        let two_item = items[two_place];
                        let two_tag = self.tags[usize::from(two_item)];
                        let diff = one_tag.direction.abs_diff(two_tag.direction);
                        if (diff <= reach || DIRECTIONS - diff <= reach)
                            && one_tag.meets(two_tag, corner)
                            && touches(one_box, &boxes[two_place], weld_limit)
                        {
                            let (a, b) = (self.slots[usize::from(one_item)], self.slots[usize::from(two_item)]);
                            pairs.push(u64::from(a.min(b)) << 32 | u64::from(a.max(b)));
                        }
                    }
                }
            }
        }
        for place in 0..tight {
            let one = &boxes[place];
            let one_item = items[place];
            for other in tight..count {
                if touches(one, &boxes[other], weld_limit) {
                    self.note(one_item, items[other], corner, pairs);
                }
            }
        }
        self.collect((&items[tight..], &boxes[tight..]), corner, pairs);
        if pairs.len() > 1 {
            pairs.sort_unstable();
        }
    }

    fn collect_near(
        &self,
        cell: (&[u16], &[[f32; 4]]),
        reach: u16,
        corner: [u16; 2],
        table: &Table,
        pairs: &mut Vec<u64>,
        sweep: &mut SweepState,
    ) {
        let (items, boxes) = cell;
        let direction_of = |place: usize| self.tags[usize::from(items[place])].direction;
        let count = items.len();
        let tight = count - (0..count).rev().take_while(|place| direction_of(*place) == ANY).count();
        if tight >= SWEEP_MIN && reach < DIRECTIONS / 2 {
            let center = [
                table.origin[0] + (f32::from(corner[0]) + 0.5) * table.cell,
                table.origin[1] + (f32::from(corner[1]) + 0.5) * table.cell,
            ];
            self.collect_sweep(items, boxes, tight, reach, corner, center, pairs, sweep);
            return;
        }
        let weld_limit = self.weld_limit;
        for place in 0..tight {
            let direction = direction_of(place);
            let ahead = (place + 1..tight).take_while(|other| direction_of(*other) - direction <= reach);
            let limit = (direction + reach).checked_sub(DIRECTIONS);
            let around = (0..place).take_while(|other| limit.is_some_and(|limit| direction_of(*other) <= limit));
            for other in ahead.chain(around).chain(tight..count) {
                if touches(&boxes[place], &boxes[other], weld_limit) {
                    self.note(items[place], items[other], corner, pairs);
                }
            }
        }
        self.collect((&items[tight..], &boxes[tight..]), corner, pairs);
        if pairs.len() > 1 {
            pairs.sort_unstable();
        }
    }

    #[inline(always)]
    fn collect(&self, (items, boxes): (&[u16], &[[f32; 4]]), corner: [u16; 2], pairs: &mut Vec<u64>) {
        let weld_limit = self.weld_limit;
        for (place, one) in boxes.iter().enumerate() {
            for (other, two) in boxes[place + 1..].iter().enumerate() {
                if touches(one, two, weld_limit) {
                    self.note(items[place], items[place + 1 + other], corner, pairs);
                }
            }
        }
    }
}

impl Tag {
    #[inline(always)]
    fn meets(self, other: Self, [column, row]: [u16; 2]) -> bool {
        (self.column.max(other.column) == column) & (self.row.max(other.row) == row) & (self.polygon != other.polygon)
    }
}

#[inline(always)]
fn touches(one: &[f32; 4], two: &[f32; 4], weld_limit: f32) -> bool {
    let low: [f32; 4] = [
        one[0].max(two[0]),
        one[1].max(two[1]),
        one[2].max(two[2]),
        one[3].max(two[3]),
    ];
    let (gap_x, gap_z) = (low[0] + low[2], low[1] + low[3]);
    let (least, most) = (gap_x.min(gap_z), gap_x.max(gap_z));
    (least < 0.0) & (most <= weld_limit) || (least == 0.0) & (most == 0.0) && one == two
}

#[inline(always)]
fn is_near([a, b]: [Point3; 2], [other_a, other_b]: [Point3; 2], weld: f32) -> bool {
    let (x, z) = (a[0], a[2]);
    let (dx, dz) = (b[0] - x, b[2] - z);
    let square = dx * dx + dz * dz;
    let reach = weld * square.sqrt() * 1.00001 + 1e-30;
    let across = |point: Point3| {
        let (p, q) = (dx * (point[2] - z), dz * (point[0] - x));
        (p - q).abs() - (p.abs() + q.abs()) * ERROR
    };
    if across(other_a) > reach || across(other_b) > reach {
        return false;
    }
    let along = |point: Point3| {
        let (p, q) = (dx * (point[0] - x), dz * (point[2] - z));
        (p + q, (p.abs() + q.abs()) * ERROR)
    };
    let ((from, from_error), (to, to_error)) = (along(other_b), along(other_a));
    let overlap = min(square, to + to_error) - max(0.0, from - from_error);
    overlap >= min(reach, square) * 0.9999 - square * ERROR
}

fn portals(polygons: &Polygons, lookup: &Lookup, climb: f32, weld: f32) -> Vec<Portal> {
    let table = &lookup.table;
    let is_crowded = lookup.entries.items.len() > CROWD * table.columns * table.rows;
    let mut portals = Vec::new();
    if polygons.len() < 2 {
        return portals;
    }
    let edges = Edges::new(polygons, table, weld, is_crowded);
    let mut join = |one: u32, two: u32, source: u16, target: u16| {
        let (one, two) = (edges.ends(one), edges.ends(two));
        let is_shared = one[0] == two[1] && one[1] == two[0];
        if !is_shared && !is_near(one, two, weld) {
            return;
        }
        let ends = if is_shared { Some([one[1], one[0]]) } else { shared(one, two, climb.into(), weld.into()) };
        if let Some([left, right]) = ends {
            portals.push(Portal { left, right, source: source.into(), target: target.into() });
        }
    };
    let mut pairs = Vec::new();
    let mut sweep = SweepState::default();
    let mut left = MAX_PAIR_CHECKS;
    for row in 0..table.rows {
        for column in 0..table.columns {
            let (items, boxes) = edges.cell(row * table.columns + column);
            let corner = [column as u16, row as u16];
            let checks = items.len() * items.len().saturating_sub(1) / 2;
            if checks > left {
                let tag = |item: &u16| (edges.slots[usize::from(*item)], edges.tags[usize::from(*item)]);
                let mut items: Vec<_> = items.iter().map(tag).collect();
                items.sort_unstable_by_key(|(slot, _)| *slot);
                for (place, (one, tag)) in items.iter().enumerate() {
                    let others = &items[place + 1..];
                    let others = &others[..others.len().min(left)];
                    for (two, other) in others.iter().filter(|(_, other)| tag.meets(*other, corner)) {
                        join(*one, *two, tag.polygon, other.polygon);
                    }
                    left -= others.len();
                }
                return portals;
            }
            left -= checks;
            pairs.clear();
            match edges.reach {
                Some(reach) => {
                    edges.collect_near((items, boxes), reach, corner, table, &mut pairs, &mut sweep);
                }
                None => edges.collect((items, boxes), corner, &mut pairs),
            }
            for pair in &pairs {
                let (one, two) = ((*pair >> 32) as u32, *pair as u32);
                join(one, two, polygons.owners[one as usize], polygons.owners[two as usize]);
            }
        }
    }
    portals
}

fn shared([a1, b1]: [Point3; 2], [a2, b2]: [Point3; 2], climb: f64, weld: f64) -> Option<[Point3; 2]> {
    let [ax, ay, az] = a1.map(f64::from);
    let (dx, dz) = (f64::from(b1[0]) - ax, f64::from(b1[2]) - az);
    let (offset_a, offset_b) =
        ([f64::from(a2[0]) - ax, f64::from(a2[2]) - az], [f64::from(b2[0]) - ax, f64::from(b2[2]) - az]);
    let square = dx * dx + dz * dz;
    let length = square.sqrt();
    let across = |offset: [f64; 2]| (dx * offset[1] - dz * offset[0]).abs() <= weld * length;
    if !across(offset_a) || !across(offset_b) || length <= max(weld, 1e-6) {
        return None;
    }
    let along = |offset: [f64; 2]| (dx * offset[0] + dz * offset[1]) / square;
    let (from, to) = (along(offset_b), along(offset_a));
    let (start, end) = (max(0.0, from), min(1.0, to));
    if (end - start) * length <= weld {
        return None;
    }
    let heights = |part: f64| {
        let other = (part - from) / (to - from);
        let [y1, y2, y3] = [b1[1], b2[1], a2[1]].map(f64::from);
        (ay + (y1 - ay) * part, y2 + (y3 - y2) * other)
    };
    let gap_at = |part: f64| {
        let (first, second) = heights(part);
        first - second
    };
    let gap = gap_at(start);
    let change = gap_at(end) - gap;
    let (mut low, mut high) = (start, end);
    if change == 0.0 {
        if gap.abs() > climb {
            return None;
        }
    } else {
        let (lower, upper) = ((-climb - gap) / change, (climb - gap) / change);
        low = start + (end - start) * max(0.0, min(lower, upper));
        high = start + (end - start) * min(1.0, max(lower, upper));
        if (high - low) * length <= weld {
            return None;
        }
    }
    let point = |part: f64| {
        let (first, second) = heights(part);
        [(ax + dx * part) as f32, max(first, second) as f32, (az + dz * part) as f32]
    };
    let (left, right) = (point(high), point(low));
    (flat_distance_squared(left, right) > 0.0).then_some([left, right])
}

impl Links {
    pub fn new(polygons: &Polygons, lookup: &Lookup, climb: f32, weld: f32) -> Self {
        let portals = portals(polygons, lookup, climb, weld);
        let mut first = vec![0; polygons.len() + 1];
        for portal in &portals {
            first[portal.source as usize] += 1;
            first[portal.target as usize] += 1;
        }
        let mut total = 0;
        for count in &mut first {
            total += std::mem::replace(count, total);
        }
        let mut links = vec![Link::default(); portals.len() * 2];
        let mut ends = vec![Ends::default(); portals.len() * 2];
        for Portal { left, right, source, target } in portals {
            let middle = [0, 1, 2].map(|axis| (left[axis] + right[axis]) * 0.5);
            for (from, to, left, right) in [(source, target, left, right), (target, source, right, left)] {
                let next = &mut first[from as usize];
                links[*next as usize] = Link { middle, target: to };
                ends[*next as usize] = Ends { left, right, source: from };
                *next += 1;
            }
        }
        first.rotate_right(1);
        first[0] = 0;
        let mut links = Self { first, links, ends, components: Vec::new() };
        links.connect();
        links
    }

    #[inline(always)]
    pub fn of(&self, polygon: usize) -> Range<usize> {
        self.first[polygon] as usize..self.first[polygon + 1] as usize
    }

    fn connect(&mut self) {
        let mut components = vec![u16::MAX; self.first.len() - 1];
        let mut pending = Vec::with_capacity(components.len());
        for start in 0..components.len() {
            if components[start] != u16::MAX {
                continue;
            }
            components[start] = start as u16;
            pending.push(start);
            while let Some(polygon) = pending.pop() {
                for link in &self.links[self.of(polygon)] {
                    let component = &mut components[link.target as usize];
                    if *component == u16::MAX {
                        *component = start as u16;
                        pending.push(link.target as usize);
                    }
                }
            }
        }
        self.components = components;
    }
}
