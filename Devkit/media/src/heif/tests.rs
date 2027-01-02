use super::*;
use crate::{
    Source, loom_media_close, loom_media_open_bytes, loom_media_refusal, loom_media_take_still,
};
use image::{RgbaImage, imageops};

const GRID: &[u8] = include_bytes!("../../fixtures/grid.heic");
const TURNED: &[u8] = include_bytes!("../../fixtures/turned.heic");
const P3: &[u8] = include_bytes!("../../fixtures/p3.heic");
const AVIF: &[u8] = include_bytes!("../../fixtures/sample.avif");
const LARGE: &[u8] = include_bytes!("../../fixtures/large.avif");

const ALPHA: &[u8] = include_bytes!("../../fixtures/alpha.avif");
const MASK: &[u8] = include_bytes!("../../fixtures/mask.heic");

const ORANGE: [u8; 3] = [230, 120, 60];
const GREEN: [u8; 3] = [40, 140, 70];
const BLUE: [u8; 3] = [51, 76, 204];
const GRAY: [u8; 3] = [128, 128, 128];

fn shown(data: &[u8]) -> RgbaImage {
    let media = Media::open(data).unwrap_or_else(|| panic!("{:?}", loom_media_refusal()));
    assert!(matches!(media.source, Source::Pixels(_) | Source::Packed(_)));
    assert_eq!((media.starts.len(), media.duration), (1, 0));
    let mut pixels = vec![0; media.size.bytes];
    media.render(0., &mut pixels).unwrap();
    RgbaImage::from_raw(media.size.width, media.size.height, pixels).unwrap()
}

fn refusal(data: &[u8]) -> String {
    assert_eq!(loom_media_open_bytes(data.into()), 0);
    loom_media_refusal().unwrap()
}

#[track_caller]
fn assert_color(picture: &RgbaImage, x: u32, y: u32, expected: [u8; 3]) {
    let [red, green, blue, alpha] = picture.get_pixel(x, y).0;
    let apart = [red, green, blue]
        .iter()
        .zip(expected)
        .map(|(found, expected)| found.abs_diff(expected))
        .max();
    assert!(
        apart <= Some(4) && alpha == 255,
        "{:?} at {x}x{y}, not {expected:?}",
        picture.get_pixel(x, y)
    );
}

#[track_caller]
fn assert_inside(
    picture: &RgbaImage,
    at: (u32, u32),
    other: &RgbaImage,
    from: (u32, u32),
    size: (u32, u32),
) {
    let part = |image: &RgbaImage, (x, y): (u32, u32)| {
        imageops::crop_imm(image, x + 4, y + 4, size.0 - 8, size.1 - 8).to_image()
    };
    assert!(part(picture, at) == part(other, from));
}

fn find(data: &[u8], name: &[u8]) -> usize {
    data.windows(name.len()).position(|found| found == name).unwrap()
}

#[test]
fn the_tiles_of_a_photo_are_joined_and_cut_to_its_size() {
    let picture = shown(GRID);
    assert_eq!(picture.dimensions(), (1200, 700));
    assert_color(&picture, 450, 250, ORANGE);
    assert_color(&picture, 900, 175, GREEN);
    assert_color(&picture, 300, 525, BLUE);
    assert_color(&picture, 900, 525, GRAY);
    for x in [511, 512, 1023, 1024, 1199] {
        assert_color(&picture, x, 100, if x < 600 { ORANGE } else { GREEN });
    }
    for y in [511, 512, 699] {
        assert_color(&picture, 100, y, BLUE);
        assert_color(&picture, 1100, y, GRAY);
    }
}

#[test]
fn a_photo_turned_by_apple_is_shown_as_apple_shows_it() {
    let picture = shown(TURNED);
    assert_eq!(picture.dimensions(), (64, 96));
    assert_color(&picture, 26, 36, ORANGE);
    assert_color(&picture, 48, 24, BLUE);
    assert_color(&picture, 16, 72, GREEN);
    assert_color(&picture, 48, 72, GRAY);
}

#[test]
fn every_rotation_and_mirroring_is_applied_in_the_order_of_the_file() {
    let (turn, mirror) = (find(TURNED, b"irot") + 4, find(TURNED, b"imir"));
    let patched = |angle: u8, axis: Option<u8>| {
        let mut data = TURNED.to_vec();
        data[turn] = angle;
        match axis {
            Some(axis) => data[mirror + 4] = axis,
            None => data[mirror..mirror + 4].copy_from_slice(b"free"),
        }
        shown(&data)
    };
    let upright = patched(0, None);
    assert_eq!(upright.dimensions(), (96, 64));
    for angle in 0..4 {
        let turned = match angle {
            1 => imageops::rotate270(&upright),
            2 => imageops::rotate180(&upright),
            3 => imageops::rotate90(&upright),
            _ => upright.clone(),
        };
        assert!(patched(angle, None) == turned, "{angle}");
        assert!(patched(angle, Some(0)) == imageops::flip_vertical(&turned), "{angle} 0");
        assert!(patched(angle, Some(1)) == imageops::flip_horizontal(&turned), "{angle} 1");
    }
}

#[test]
fn the_colors_of_a_display_p3_photo_are_converted_to_srgb() {
    let converted = shown(P3);
    assert_eq!(converted.dimensions(), (96, 64));
    assert_color(&converted, 36, 26, [247, 112, 38]);
    assert_color(&converted, 72, 16, [0, 142, 61]);
    assert_color(&converted, 72, 48, GRAY);
    let mut plain = P3.to_vec();
    let color = find(P3, b"colr");
    plain[color..color + 4].copy_from_slice(b"free");
    assert_color(&shown(&plain), 36, 26, ORANGE);
}

#[test]
fn an_avif_photo_is_shown() {
    let picture = shown(AVIF);
    assert_eq!(picture.dimensions(), (96, 64));
    assert_color(&picture, 24, 16, ORANGE);
    assert_color(&picture, 72, 16, GREEN);
    assert_color(&picture, 24, 48, BLUE);
    assert_color(&picture, 72, 48, GRAY);
}

#[test]
fn an_avif_mask_is_applied_to_each_color_once() {
    let picture = shown(ALPHA);
    assert_eq!(picture.dimensions(), (96, 64));
    for (x, _, pixel) in picture.enumerate_pixels() {
        let band = (x / 24) as u8;
        let [r, g, b, a] = pixel.0;
        assert_eq!(a, band * 85);
        for (value, step) in [(r, 20), (g, 30), (b, 40)] {
            assert!(value.abs_diff(step * band) <= 2 && value <= a);
        }
    }
}

#[test]
fn a_separate_grid_is_cropped_and_turned_with_its_premultiplied_picture() {
    let picture = shown(MASK);
    assert_eq!(picture.dimensions(), (64, 112));
    for (_, y, pixel) in picture.enumerate_pixels() {
        let alpha = if y < 56 { 128 } else { 64 };
        assert_eq!(pixel[3], alpha);
        assert!(pixel.0[..3].iter().all(|v| v.abs_diff(alpha / 2) <= 1));
    }
}

#[test]
fn other_auxiliary_pictures_are_not_opacity() {
    let mut other = ALPHA.to_vec();
    let name = find(ALPHA, b"auxiliary:alpha");
    other[name + 10..name + 15].copy_from_slice(b"depth");
    assert!(shown(&other).pixels().all(|pixel| pixel[3] == 255));
    let mut unrelated = ALPHA.to_vec();
    unrelated[find(ALPHA, b"auxl") + 9] = 3;
    assert!(shown(&unrelated).pixels().all(|pixel| pixel[3] == 255));
}

#[test]
fn an_incomplete_or_mismatched_mask_is_refused() {
    for (at, value) in [
        (find(MASK, b"prem") + 9, 3),
        (find(MASK, b"dimg") + 11, 5),
        (find(MASK, b"auxl") + 7, 2),
        (find(MASK, b"auxC") + 4, 1),
        (MASK.len() - 3, 127),
    ] {
        let mut bad = MASK.to_vec();
        bad[at] = value;
        assert!(matches!(Picture::read(&bad), Err(reason) if reason == DAMAGED), "{at}");
    }
    let mut broken = ALPHA.to_vec();
    let data = find(ALPHA, b"mdat") + 4;
    broken[data..data + 20].fill(0);
    assert_eq!(refusal(&broken), "its AV1 picture wasn't decoded");
    let mut duplicate = MASK.to_vec();
    let at = find(MASK, b"prem");
    let original = find(MASK, b"auxl");
    duplicate[at..at + 10].copy_from_slice(&MASK[original..original + 10]);
    assert_eq!(refusal(&duplicate), DAMAGED);
    let mut missing = MASK.to_vec();
    let (file, _) = Container::parse(MASK).unwrap();
    let (start, length) = file.places[&3].extents[0];
    missing[start as usize + 4..(start + length) as usize].fill(0);
    assert_eq!(refusal(&missing), "its HEVC picture wasn't decoded");
}

#[test]
fn an_avif_picture_may_start_with_its_own_delimiter() {
    let (file, _) = Container::parse(AVIF).unwrap();
    let mut tile = Vec::new();
    file.append(file.primary, &mut tile).unwrap();
    let tile = tile.strip_prefix(&DELIMITER).unwrap_or(&tile);
    for tile in [tile.to_vec(), [&DELIMITER[..], tile].concat()] {
        let made = Made {
            size: (96, 64),
            side: (96, 64),
            coded: b"av01",
            record: b"av1C",
            config: file.property(file.primary, b"av1C").unwrap().to_vec(),
            tile,
            ..Made::new(1, 1)
        };
        assert_color(&shown(&made.file()), 24, 16, ORANGE);
    }
}

#[test]
fn a_photo_is_kept_at_the_size_it_is_shown_at() {
    let media = loom_media_open_bytes(GRID.into());
    let (width, height, pixels) = loom_media_take_still(media, 300).unwrap();
    assert_eq!((width, height, pixels.len()), (300, 175, 300 * 175 * 4));
    loom_media_close(media);
}

fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let size = (body.len() as u32 + 8).to_be_bytes();
    [&size[..], kind, body].concat()
}

fn full(kind: &[u8; 4], version: u8, flags: u8, body: &[u8]) -> Vec<u8> {
    boxed(kind, &[&[version, 0, 0, flags], body].concat())
}

fn words(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_be_bytes()).collect()
}

#[derive(Clone)]
struct Made {
    rows: u32,
    columns: u32,
    size: (u32, u32),
    tiles: u32,
    brand: &'static [u8; 4],
    coded: &'static [u8; 4],
    record: &'static [u8; 4],
    config: Vec<u8>,
    tile: Vec<u8>,
    side: (u32, u32),
    extra: Vec<Vec<u8>>,
}

impl Made {
    fn new(columns: u32, rows: u32) -> Self {
        let (file, tiles) = Container::parse(GRID).unwrap();
        let mut tile = Vec::new();
        file.append(tiles[0], &mut tile).unwrap();
        Self {
            rows,
            columns,
            size: (columns * 512, rows * 512),
            tiles: columns * rows,
            brand: b"heic",
            coded: b"hvc1",
            record: b"hvcC",
            config: file.property(tiles[0], b"hvcC").unwrap().to_vec(),
            tile,
            side: (512, 512),
            extra: Vec::new(),
        }
    }

    fn file(&self) -> Vec<u8> {
        let kind = boxed(b"ftyp", &[&self.brand[..], &[0; 4], b"mif1"].concat());
        let meta = self.meta(0);
        let at = (kind.len() + meta.len() + 8) as u32;
        [kind, self.meta(at), boxed(b"mdat", &self.tile)].concat()
    }

    fn meta(&self, at: u32) -> Vec<u8> {
        let ids = 2..2 + self.tiles as u16;
        let entry = |id: u16, kind: &[u8; 4]| {
            let body = [&id.to_be_bytes()[..], &[0, 0], kind, &[0]].concat();
            full(b"infe", 2, 0, &body)
        };
        let mut entries = (self.tiles as u16 + 1).to_be_bytes().to_vec();
        entries.extend(entry(1, b"grid"));
        ids.clone().for_each(|id| entries.extend(entry(id, self.coded)));
        let is_long = self.size.0.max(self.size.1) > 0xffff;
        let mut grid = vec![0, u8::from(is_long), self.rows as u8 - 1, self.columns as u8 - 1];
        for side in [self.size.0, self.size.1] {
            if is_long {
                grid.extend(side.to_be_bytes());
            } else {
                grid.extend((side as u16).to_be_bytes());
            }
        }
        let mut places = vec![0x44, 0];
        places.extend((self.tiles as u16 + 1).to_be_bytes());
        places.extend([0, 1, 0, 1, 0, 0, 0, 1]);
        places.extend(words(&[0, grid.len() as u32]));
        for id in ids.clone() {
            places.extend(id.to_be_bytes());
            places.extend([0, 0, 0, 0, 0, 1]);
            places.extend(words(&[at, self.tile.len() as u32]));
        }
        let mut references = [1u16.to_be_bytes(), (self.tiles as u16).to_be_bytes()].concat();
        ids.clone().for_each(|id| references.extend(id.to_be_bytes()));
        let mut properties = vec![
            boxed(self.record, &self.config),
            full(b"ispe", 0, 0, &words(&[self.side.0, self.side.1])),
        ];
        properties.extend(self.extra.clone());
        let mut associations = words(&[self.tiles + 1]);
        associations.extend(1u16.to_be_bytes());
        associations.push(self.extra.len() as u8);
        associations.extend((0..self.extra.len() as u8).map(|index| 3 + index));
        for id in ids {
            associations.extend(id.to_be_bytes());
            associations.extend([2, 1, 2]);
        }
        let tables = [boxed(b"ipco", &properties.concat()), full(b"ipma", 0, 0, &associations)];
        let body = [
            full(b"pitm", 0, 0, &[0, 1]),
            full(b"iinf", 0, 0, &entries),
            full(b"iloc", 1, 0, &places),
            full(b"iref", 0, 0, &boxed(b"dimg", &references)),
            boxed(b"iprp", &tables.concat()),
            boxed(b"idat", &grid),
        ];
        full(b"meta", 0, 0, &body.concat())
    }
}

#[test]
fn a_photo_larger_than_the_canvas_is_read_at_a_half() {
    let mut made = Made::new(11, 8);
    assert_eq!(shown(&made.file()).dimensions(), (2816, 2048));
    made.size = (5600, 4001);
    let halved = shown(&made.file());
    assert_eq!(halved.dimensions(), (2800, 2001));
    let small = Made { size: (600, 600), ..Made::new(2, 2) };
    let tile = shown(&Made::new(1, 1).file());
    let joined = shown(&small.file());
    assert_eq!(joined.dimensions(), (600, 600));
    assert_inside(&joined, (0, 0), &tile, (0, 0), (512, 512));
    assert_inside(&joined, (512, 512), &tile, (0, 0), (88, 88));
}

#[test]
fn a_single_picture_larger_than_the_canvas_is_read_at_a_half() {
    let (file, _) = Container::parse(LARGE).unwrap();
    let mut tile = Vec::new();
    file.append(file.primary, &mut tile).unwrap();
    let mut made = Made {
        size: (5000, 3500),
        side: (5000, 3500),
        coded: b"av01",
        record: b"av1C",
        config: file.property(file.primary, b"av1C").unwrap().to_vec(),
        tile,
        ..Made::new(1, 1)
    };
    assert_eq!(refusal(&made.file()), "it has too few bytes for a picture of 5000x3500");
    let padding = [&[0x7a, 0xf0, 0xa2, 0x04][..], &[0; 69_999], &[0x80]].concat();
    made.tile.splice(0..0, padding);
    let halved = shown(&made.file());
    assert_eq!(halved.dimensions(), (2500, 1750));
    assert_color(&halved, 2499, 1749, ORANGE);
}

#[test]
fn a_clean_aperture_cuts_the_picture() {
    let aperture = |values: [i32; 8]| {
        let body: Vec<u8> = values.iter().flat_map(|value| value.to_be_bytes()).collect();
        Made { size: (512, 512), extra: vec![boxed(b"clap", &body)], ..Made::new(1, 1) }.file()
    };
    let whole = shown(&Made::new(1, 1).file());
    let cut = shown(&aperture([200, 1, 100, 1, -156, 1, -412, 2]));
    assert_eq!(cut.dimensions(), (200, 100));
    assert_inside(&cut, (0, 0), &whole, (0, 0), (200, 100));
    let middle = shown(&aperture([200, 1, 100, 1, 0, 1, 0, 1]));
    assert_eq!(middle.dimensions(), (200, 100));
    assert_inside(&middle, (0, 0), &whole, (156, 206), (200, 100));
    for values in [
        [0, 1, 100, 1, 0, 1, 0, 1],
        [200, 0, 100, 1, 0, 1, 0, 1],
        [513, 1, 100, 1, 0, 1, 0, 1],
        [200, 1, 100, 1, 157, 1, 0, 1],
        [200, 1, 100, 1, i32::MIN, 1, 0, 1],
        [200, 1, 100, 1, 0, 0, 0, 1],
    ] {
        assert_eq!(refusal(&aperture(values)), DAMAGED, "{values:?}");
    }
}

#[test]
fn a_picture_over_the_limits_or_with_wrong_tiles_is_refused_before_ffmpeg_runs() {
    let refused = |made: Made| match Picture::read(&made.file()) {
        Ok(_) => panic!("read"),
        Err(reason) => reason,
    };
    let sized = |columns, rows, size| Made { size, ..Made::new(columns, rows) };
    assert_eq!(refused(sized(2, 2, (1025, 600))), DAMAGED);
    assert_eq!(refused(sized(2, 2, (512, 600))), DAMAGED);
    assert_eq!(refused(sized(2, 2, (0, 600))), DAMAGED);
    assert_eq!(refused(sized(33, 1, (16_385, 512))), "16385x512 is too large");
    assert_eq!(refused(sized(20, 11, (10_240, 5_632))), "10240x5632 is too large");
    assert_eq!(refused(sized(27, 20, (13_824, 10_240))), "13824x10240 is too large");
    let mut flat = Made::new(11, 8);
    flat.tile = [words(&[10]), vec![1; 10]].concat();
    assert_eq!(refused(flat), "it has too few bytes for a picture of 5632x4096");
    let missing = Made { tiles: 3, ..Made::new(2, 2) };
    assert_eq!(refused(missing), DAMAGED);
    let unknown = Made { coded: b"jpeg", ..Made::new(1, 1) };
    assert_eq!(refused(unknown), DAMAGED);
    let wrong_side = Made { side: (0, 512), ..Made::new(1, 1) };
    assert_eq!(refused(wrong_side), DAMAGED);
    let huge_side =
        Made { side: (u32::MAX, u32::MAX), size: (u32::MAX, u32::MAX), ..Made::new(1, 1) };
    assert_eq!(refused(huge_side), "4294967295x4294967295 is too large");
    let huge_tile = Made { side: (10_000, 10_000), ..Made::new(1, 1) };
    assert_eq!(refused(huge_tile), "512x512 is too large");
    let mut config = Made::new(1, 1);
    config.config.resize(MAX_CONFIG + 1, 0);
    assert_eq!(refused(config), DAMAGED);
}

#[test]
fn a_tile_that_is_not_what_the_container_says_is_not_shown() {
    let failed = "its HEVC picture wasn't decoded";
    let taller = Made { side: (512, 1024), size: (512, 1024), ..Made::new(1, 1) };
    assert_eq!(refusal(&taller.file()), failed);
    let mut broken = Made::new(2, 2);
    broken.tile[4..].fill(0x55);
    assert_eq!(refusal(&broken.file()), failed);
    let mut empty = Made::new(1, 1);
    empty.tile = words(&[0]);
    assert_eq!(refusal(&empty.file()), failed);
}

#[test]
fn other_kinds_of_pictures_say_why_they_are_not_shown() {
    let mut data = GRID.to_vec();
    let entry = find(&data, b"grid");
    data[entry..entry + 4].copy_from_slice(b"iovl");
    assert_eq!(
        refusal(&data),
        "its picture is of the kind iovl, and only HEVC and AV1 pictures are read"
    );
    let brand = Made { brand: b"mif1", ..Made::new(1, 1) };
    assert_eq!(shown(&brand.file()).dimensions(), (512, 512));
    assert!(!is_picture(&boxed(b"ftyp", b"isom\0\0\0\0mif1")));
    assert!(is_picture(&[boxed(b"ftyp", b"heic\0\0\0\0mif1"), boxed(b"meta", b"")].concat()));
    assert!(!is_picture(&[boxed(b"ftyp", b"avis\0\0\0\0avif"), boxed(b"meta", b"")].concat()));
    assert_eq!(
        refusal(&[boxed(b"ftyp", b"heic\0\0\0\0mif1"), boxed(b"meta", b"")].concat()),
        DAMAGED
    );
}

#[test]
fn every_cut_and_changed_byte_of_a_container_is_read_safely() {
    for data in [TURNED, P3, AVIF, ALPHA, MASK, &Made::new(2, 2).file()] {
        for length in 0..data.len() {
            let cut = &data[..length];
            if is_picture(cut) {
                let _ = Picture::read(cut);
            }
        }
        let header = find(data, b"mdat");
        let mut changed = data.to_vec();
        for at in 0..header {
            for value in [0, 1, 0x7f, 0x80, 0xff, data[at] ^ 1, data[at] ^ 0x10] {
                changed[at] = value;
                if is_picture(&changed) {
                    let _ = Picture::read(&changed);
                }
            }
            changed[at] = data[at];
        }
    }
}

#[test]
fn unpremultiply_matches_division_for_every_channel_alpha_pair_and_tail_length() {
    let reference = |pixels: &mut [u8]| {
        for [r, g, b, a] in pixels.as_chunks_mut::<4>().0 {
            let alpha = u32::from(*a);
            for channel in [r, g, b] {
                let value = u32::from(*channel) * 255 + alpha / 2;
                *channel = value.checked_div(alpha).unwrap_or_default().min(255) as u8;
            }
        }
    };
    let mut actual = Vec::with_capacity(256 * 256 * 4);
    for alpha in 0u8..=255 {
        for channel in 0u8..=255 {
            actual.extend_from_slice(&[channel, 255 - channel, channel ^ 0x5a, alpha]);
        }
    }
    let mut expected = actual.clone();
    reference(&mut expected);
    unpremultiply(&mut actual);
    assert_eq!(actual, expected);

    for len in 0..=67 {
        let mut actual: Vec<u8> = (0..len)
            .map(|i| match i % 4 {
                3 if i < 32 => 255,
                3 => ((i * 37) % 256) as u8,
                _ => ((i * 73 + 19) % 256) as u8,
            })
            .collect();
        let mut expected = actual.clone();
        reference(&mut expected);
        unpremultiply(&mut actual);
        assert_eq!(actual, expected, "len {len}");
    }
}
