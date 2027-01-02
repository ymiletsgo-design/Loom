use super::{
    MAX_INFO, MAX_INPUT, Media, Size,
    jpeg::{MAX_FILE_PIXELS, PIXELS_PER_BYTE},
    process, read_bounded,
    video::boxes,
};
use image::{ColorType, ImageDecoder, ImageResult, metadata::Orientation};
use moxcms::ColorProfile;
use std::{collections::HashMap, io::Write};
use tempfile::NamedTempFile;

const MAX_FILE_EDGE: usize = 16_384;
const MAX_ENTRIES: usize = 4096;
const MAX_TILES: usize = 512;
const MAX_CONFIG: usize = 64 << 10;
const START: [u8; 4] = [0, 0, 0, 1];
const DELIMITER: [u8; 2] = [0x12, 0];
const DAMAGED: &str = "its HEIF container is damaged or incomplete";

pub(super) fn is_picture(data: &[u8]) -> bool {
    let Some((b"ftyp", brands)) = boxes(data).next() else {
        return false;
    };
    let (brands, _) = brands.as_chunks::<4>();
    !matches!(brands.first(), Some(b"msf1" | b"hevc" | b"hevx" | b"avis"))
        && brands
            .iter()
            .any(|brand| matches!(brand, b"mif1" | b"heic" | b"heix" | b"heim" | b"heis" | b"avif"))
        && boxes(data).any(|(kind, _)| kind == b"meta")
}

pub(super) fn decode(data: &[u8]) -> Result<Media, String> {
    Picture::read(data)?.decode()
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, length: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(length)?;
        self.0 = rest;
        Some(taken)
    }

    fn number(&mut self, width: usize) -> Option<u64> {
        if width > 8 {
            return None;
        }
        let bytes = self.take(width)?;
        Some(bytes.iter().fold(0, |all, &byte| all << 8 | u64::from(byte)))
    }

    fn count(&mut self, width: usize) -> Option<usize> {
        usize::try_from(self.number(width)?).ok()
    }

    fn short_or_long(&mut self, is_long: bool) -> Option<u32> {
        u32::try_from(self.number(if is_long { 4 } else { 2 })?).ok()
    }

    fn version(&mut self) -> Option<(u64, u64)> {
        Some((self.number(1)?, self.number(3)?))
    }
}

struct Place {
    is_in_meta: bool,
    extents: Vec<(u64, u64)>,
}

#[derive(Default)]
struct Container<'a> {
    file: &'a [u8],
    idat: &'a [u8],
    primary: u32,
    kinds: HashMap<u32, [u8; 4]>,
    places: HashMap<u32, Place>,
    properties: Vec<(&'a [u8], &'a [u8])>,
    owned: HashMap<u32, Vec<usize>>,
    grids: HashMap<u32, Vec<u32>>,
    alpha: Option<u32>,
    premultiplied: bool,
}

impl<'a> Container<'a> {
    fn parse(file: &'a [u8]) -> Option<(Self, Vec<u32>)> {
        let (_, meta) = boxes(file).find(|(kind, _)| *kind == b"meta")?;
        let mut container = Self { file, ..Self::default() };
        let mut references = None;
        for (kind, body) in boxes(meta.get(4..)?) {
            match kind {
                b"pitm" => {
                    let mut fields = Fields(body);
                    let (version, _) = fields.version()?;
                    container.primary = fields.short_or_long(version > 0)?;
                }
                b"iinf" => container.items(body)?,
                b"iloc" => container.locations(body)?,
                b"iprp" => container.associations(body)?,
                b"iref" => {
                    if references.replace(body).is_some() {
                        return None;
                    }
                }
                b"idat" => container.idat = body,
                _ => {}
            }
        }
        if let Some(references) = references {
            container.references(references)?;
        }
        let tiles = container.grids.remove(&container.primary).unwrap_or_default();
        Some((container, tiles))
    }

    fn references(&mut self, body: &[u8]) -> Option<()> {
        let mut fields = Fields(body);
        let long = match fields.version()? {
            (0, 0) => false,
            (1, 0) => true,
            _ => return None,
        };
        let mut total = 0;
        let mut prem = None;
        for (kind, body) in boxes(fields.0) {
            if !matches!(kind, b"dimg" | b"auxl" | b"prem") {
                continue;
            }
            let mut fields = Fields(body);
            let id = fields.short_or_long(long)?;
            let count = fields.count(2)?;
            total += count;
            if count == 0 || total > MAX_ENTRIES {
                return None;
            }
            let to = (0..count).map(|_| fields.short_or_long(long)).collect::<Option<Vec<_>>>()?;
            if !fields.0.is_empty() {
                return None;
            }
            match kind {
                b"dimg" => {
                    if self.grids.insert(id, to).is_some() {
                        return None;
                    }
                }
                b"auxl" if to.contains(&self.primary) && self.is_alpha(id)? => {
                    if id == self.primary || self.alpha.replace(id).is_some() {
                        return None;
                    }
                }
                b"prem" if id == self.primary => {
                    if count != 1 || prem.replace(to[0]).is_some() {
                        return None;
                    }
                }
                _ => {}
            }
        }
        self.premultiplied = prem.is_some();
        (!self.premultiplied || prem == self.alpha).then_some(())
    }

    fn is_alpha(&self, id: u32) -> Option<bool> {
        let mut properties = self.owned(id).filter(|(kind, _)| *kind == b"auxC");
        let Some((_, body)) = properties.next() else {
            return Some(false);
        };
        if properties.next().is_some() {
            return None;
        }
        let name = body.strip_prefix(&[0; 4])?;
        for urn in [
            b"urn:mpeg:hevc:2015:auxid:1".as_slice(),
            b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha",
        ] {
            if let Some(rest) = name.strip_prefix(urn) {
                return Some(*rest.first()? == 0);
            }
        }
        Some(false)
    }

    fn items(&mut self, body: &'a [u8]) -> Option<()> {
        let mut fields = Fields(body);
        let (version, _) = fields.version()?;
        fields.number(if version == 0 { 2 } else { 4 })?;
        for (_, entry) in boxes(fields.0).filter(|(kind, _)| *kind == b"infe") {
            let mut fields = Fields(entry);
            let (version, _) = fields.version()?;
            if version < 2 {
                continue;
            }
            let id = fields.short_or_long(version > 2)?;
            let protection = fields.number(2)?;
            let kind = fields.take(4)?.try_into().ok()?;
            if protection == 0 {
                self.kinds.insert(id, kind);
            }
            if self.kinds.len() > MAX_ENTRIES {
                return None;
            }
        }
        Some(())
    }

    fn locations(&mut self, body: &[u8]) -> Option<()> {
        let mut fields = Fields(body);
        let (version, _) = fields.version()?;
        let sizes = fields.number(2)? as usize;
        let (offset, length, base) = (sizes >> 12, sizes >> 8 & 15, sizes >> 4 & 15);
        let index = if version == 0 { 0 } else { sizes & 15 };
        let count = fields.count(if version < 2 { 2 } else { 4 })?;
        if count > MAX_ENTRIES {
            return None;
        }
        let mut total = 0;
        for _ in 0..count {
            let id = fields.short_or_long(version > 1)?;
            let method = if version == 0 { 0 } else { fields.number(2)? & 15 };
            let elsewhere = fields.number(2)?;
            let base = fields.number(base)?;
            let parts = fields.count(2)?;
            total += parts;
            if total > MAX_ENTRIES {
                return None;
            }
            let mut extents = Vec::with_capacity(parts);
            for _ in 0..parts {
                fields.number(index)?;
                let start = base.checked_add(fields.number(offset)?)?;
                extents.push((start, fields.number(length)?));
            }
            if method < 2 && elsewhere == 0 {
                self.places.insert(id, Place { is_in_meta: method == 1, extents });
            }
        }
        Some(())
    }

    fn associations(&mut self, body: &'a [u8]) -> Option<()> {
        for (kind, body) in boxes(body) {
            if kind == b"ipco" {
                self.properties = boxes(body).take(MAX_ENTRIES).collect();
            }
            if kind != b"ipma" {
                continue;
            }
            let mut fields = Fields(body);
            let (version, flags) = fields.version()?;
            let count = fields.count(4)?;
            if count > MAX_ENTRIES {
                return None;
            }
            let width = if flags & 1 == 0 { 1 } else { 2 };
            for _ in 0..count {
                let id = fields.short_or_long(version > 0)?;
                let indices = (0..fields.number(1)?)
                    .map(|_| Some(fields.count(width)? % (1 << (width * 8 - 1))))
                    .collect::<Option<Vec<_>>>()?;
                self.owned.insert(id, indices);
                if self.owned.len() > MAX_ENTRIES {
                    return None;
                }
            }
        }
        Some(())
    }

    fn owned(&self, id: u32) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
        let indices = self.owned.get(&id).into_iter().flatten();
        indices.filter_map(|index| self.properties.get(index.checked_sub(1)?).copied())
    }

    fn property(&self, id: u32, name: &[u8]) -> Option<&'a [u8]> {
        self.owned(id).find_map(|(kind, body)| (kind == name).then_some(body))
    }

    fn size(&self, id: u32) -> Option<(u32, u32)> {
        let mut fields = Fields(self.property(id, b"ispe")?.get(4..)?);
        Some((fields.short_or_long(true)?, fields.short_or_long(true)?))
    }

    fn append(&self, id: u32, into: &mut Vec<u8>) -> Option<()> {
        let place = self.places.get(&id)?;
        let source = if place.is_in_meta { self.idat } else { self.file };
        for &(start, length) in &place.extents {
            let start = usize::try_from(start).ok()?;
            let end = start.checked_add(usize::try_from(length).ok()?)?;
            let part = source.get(start..end)?;
            if part.is_empty() || into.len() + part.len() > MAX_INPUT {
                return None;
            }
            into.extend_from_slice(part);
        }
        Some(())
    }
}

fn parameter_sets(config: &[u8], stream: &mut Vec<u8>) -> Option<usize> {
    let mut fields = Fields(config.get(21..)?);
    let width = (fields.number(1)? & 3) as usize + 1;
    for _ in 0..fields.number(1)? {
        fields.number(1)?;
        for _ in 0..fields.number(2)? {
            let length = fields.count(2)?;
            stream.extend(START);
            stream.extend_from_slice(fields.take(length)?);
        }
    }
    Some(width)
}

fn units(data: &[u8], width: usize, stream: &mut Vec<u8>) -> Option<()> {
    let mut fields = Fields(data);
    while !fields.0.is_empty() {
        let length = fields.count(width)?;
        stream.extend(START);
        stream.extend_from_slice(fields.take(length)?);
    }
    Some(())
}

#[derive(Clone, Copy)]
struct Codec {
    name: &'static str,
    config: &'static [u8],
    demuxer: &'static str,
    decoders: &'static [&'static str],
}

const HEVC: Codec = Codec { name: "HEVC", config: b"hvcC", demuxer: "hevc", decoders: &["hevc"] };

const AV1: Codec =
    Codec { name: "AV1", config: b"av1C", demuxer: "obu", decoders: &["libdav1d", "libaom-av1"] };

impl Codec {
    fn stream(self, file: &Container, tiles: &[u32], limit: usize) -> Option<Vec<u8>> {
        let mut stream = Vec::new();
        let mut sent: Option<(&[u8], usize)> = None;
        let mut data = Vec::new();
        for &tile in tiles {
            let config = file.property(tile, self.config)?;
            if config.len() > MAX_CONFIG {
                return None;
            }
            data.clear();
            file.append(tile, &mut data)?;
            if self.demuxer == AV1.demuxer {
                stream.extend(DELIMITER);
                stream.extend_from_slice(config.get(4..)?);
                stream.extend_from_slice(data.strip_prefix(&DELIMITER).unwrap_or(&data));
            } else {
                let width = match sent {
                    Some((sent, width)) if sent == config => width,
                    _ => parameter_sets(config, &mut stream)?,
                };
                sent = Some((config, width));
                units(&data, width, &mut stream)?;
            }
            if stream.len() > limit {
                return None;
            }
        }
        Some(stream)
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Area {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

type Turn = [i8; 4];

const UPRIGHT: Turn = [1, 0, 0, 1];
const QUARTER_LEFT: Turn = [0, 1, -1, 0];
const MIRRORED: Turn = [-1, 0, 0, 1];
const UPSIDE_DOWN: Turn = [1, 0, 0, -1];

fn then([a, b, c, d]: Turn, [e, f, g, h]: Turn) -> Turn {
    [e * a + f * c, e * b + f * d, g * a + h * c, g * b + h * d]
}

fn orientation<'a>(properties: impl Iterator<Item = (&'a [u8], &'a [u8])>) -> Orientation {
    let turn = properties.fold(UPRIGHT, |turn, (kind, body)| {
        let value = body.first().copied().unwrap_or_default();
        match kind {
            b"irot" => (0..value & 3).fold(turn, |turn, _| then(turn, QUARTER_LEFT)),
            b"imir" if value & 1 == 1 => then(turn, MIRRORED),
            b"imir" => then(turn, UPSIDE_DOWN),
            _ => turn,
        }
    });
    match turn {
        [-1, 0, 0, 1] => Orientation::FlipHorizontal,
        [-1, 0, 0, -1] => Orientation::Rotate180,
        [1, 0, 0, -1] => Orientation::FlipVertical,
        [0, -1, 1, 0] => Orientation::Rotate90,
        [0, 1, -1, 0] => Orientation::Rotate270,
        [0, 1, 1, 0] => Orientation::Rotate90FlipH,
        [0, -1, -1, 0] => Orientation::Rotate270FlipH,
        _ => Orientation::NoTransforms,
    }
}

fn aperture(body: &[u8], width: u32, height: u32) -> Option<Area> {
    let mut fields = Fields(body);
    let mut next = || u32::try_from(fields.number(4)?).ok();
    let mut fraction = || Some((next()?, next()?));
    let (across, down) = (fraction()?, fraction()?);
    let (right, lower) = (fraction()?, fraction()?);
    let side = |size: (u32, u32), shift: (u32, u32), whole: u32| {
        let kept = size.0.checked_div(size.1)?;
        let spare = i64::from(whole.checked_sub(kept)?);
        let (shift, parts) = (i64::from(shift.0 as i32), i64::from(shift.1));
        let start = (spare * parts + 2 * shift).checked_div(2 * parts)?;
        (kept > 0 && (0..=spare).contains(&start)).then_some((start as u32, kept))
    };
    let (left, width) = side(across, right, width)?;
    let (top, height) = side(down, lower, height)?;
    Some(Area { left, top, width, height })
}

#[derive(Clone, Copy)]
struct Colors {
    matrix: &'static str,
    range: &'static str,
}

fn colors<'a>(properties: impl Iterator<Item = (&'a [u8], &'a [u8])>) -> (Colors, Option<Vec<u8>>) {
    let mut colors = None;
    let mut profile = None;
    let mut is_p3 = false;
    for (_, body) in properties.filter(|(kind, _)| *kind == b"colr") {
        let Some((kind, rest)) = body.split_at_checked(4) else {
            continue;
        };
        if matches!(kind, b"prof" | b"rICC") {
            profile.get_or_insert_with(|| rest.to_vec());
        }
        if kind == b"nclx"
            && colors.is_none()
            && let &[0, primaries, 0, transfer, 0, matrix, range, ..] = rest
        {
            let matrix = match matrix {
                1 => "bt709",
                4 => "fcc",
                5 | 6 => "bt601",
                7 => "smpte240m",
                9 => "bt2020",
                _ => "auto",
            };
            let range = if range & 0x80 == 0 { "limited" } else { "full" };
            colors = Some(Colors { matrix, range });
            is_p3 = primaries == 12 && !matches!(transfer, 16 | 18);
        }
    }
    if profile.is_none() && is_p3 {
        profile = ColorProfile::new_display_p3().encode().ok();
    }
    let unsaid = Colors { matrix: "auto", range: "auto" };
    (colors.unwrap_or(unsaid), profile)
}

struct Layer {
    codec: Codec,
    stream: Vec<u8>,
    first: u32,
    tile: (u32, u32),
    columns: u32,
    rows: u32,
    width: u32,
    height: u32,
}

impl Layer {
    fn read(
        file: &Container,
        id: u32,
        derived: Vec<u32>,
        color: Option<&Self>,
    ) -> Result<Self, String> {
        let damaged = || DAMAGED.to_string();
        let (tiles, grid) = match file.kinds.get(&id).ok_or_else(damaged)? {
            b"grid" => {
                let mut bytes = Vec::new();
                file.append(id, &mut bytes).ok_or_else(damaged)?;
                (derived, Some(grid(&bytes).ok_or_else(damaged)?))
            }
            b"hvc1" | b"av01" if derived.is_empty() => (vec![id], None),
            kind => {
                return Err(format!(
                    "its picture is of the kind {}, and only HEVC and AV1 pictures are read",
                    kind.escape_ascii()
                ));
            }
        };
        let &first = tiles.first().ok_or_else(damaged)?;
        let coded = *file.kinds.get(&first).ok_or_else(damaged)?;
        let codec = match &coded {
            b"hvc1" => HEVC,
            b"av01" => AV1,
            _ => return Err(damaged()),
        };
        let tile = file.size(first).ok_or_else(damaged)?;
        let (columns, rows, width, height) = grid.unwrap_or((1, 1, tile.0, tile.1));
        if file.property(id, b"ispe").is_some() && file.size(id) != Some((width, height)) {
            return Err(damaged());
        }
        if let Some(color) = color
            && (codec.name != color.codec.name || (width, height) != (color.width, color.height))
        {
            return Err(damaged());
        }
        let covers = |whole: u32, count: u32, side: u32| {
            let all = u64::from(count) * u64::from(side);
            all >= u64::from(whole) && all - u64::from(side) < u64::from(whole)
        };
        if !covers(width, columns, tile.0) || !covers(height, rows, tile.1) {
            return Err(damaged());
        }
        let too_large = || format!("{width}x{height} is too large");
        let count = columns as usize * rows as usize;
        if width.max(height) as usize > MAX_FILE_EDGE
            || count + color.map_or(0, Self::count) > MAX_TILES
            || u64::from(tile.0) * u64::from(tile.1) > MAX_FILE_PIXELS as u64
            || width as usize * height as usize > MAX_FILE_PIXELS
            || count as u64 * u64::from(tile.0) * u64::from(tile.1) + color.map_or(0, Self::pixels)
                > 2 * MAX_FILE_PIXELS as u64
        {
            return Err(too_large());
        }
        if tiles.len() != count
            || tiles
                .iter()
                .any(|&id| file.kinds.get(&id) != Some(&coded) || file.size(id) != Some(tile))
        {
            return Err(damaged());
        }
        let limit = MAX_INPUT - color.map_or(0, |color| color.stream.len());
        let stream = codec.stream(file, &tiles, limit).ok_or_else(damaged)?;
        Ok(Self { codec, stream, first, tile, columns, rows, width, height })
    }

    fn count(&self) -> usize {
        self.columns as usize * self.rows as usize
    }

    fn pixels(&self) -> u64 {
        self.count() as u64 * u64::from(self.tile.0) * u64::from(self.tile.1)
    }

    fn complete(&self, seen: &str, index: usize) -> bool {
        let (width, height) = self.tile;
        let side = format!("#dimensions {index}: {width}x{height}");
        let prefix = format!("{index},");
        seen.lines().any(|line| line == side)
            && seen.lines().filter(|line| line.trim_start().starts_with(&prefix)).count()
                == self.count()
    }
}

struct Picture {
    color: Layer,
    alpha: Option<Layer>,
    premultiplied: bool,
    filter: String,
    canvas: Canvas,
}

impl Picture {
    fn read(data: &[u8]) -> Result<Self, String> {
        let damaged = || DAMAGED.to_string();
        let (mut file, tiles) = Container::parse(data).ok_or_else(damaged)?;
        let primary = file.primary;
        let color = Layer::read(&file, primary, tiles, None)?;
        let Layer { first, width, height, columns, rows, .. } = color;
        let too_large = || format!("{width}x{height} is too large");
        let shown = match file.property(primary, b"clap") {
            Some(body) => aperture(body, width, height).ok_or_else(damaged)?,
            None => Area { left: 0, top: 0, width, height },
        };
        let (factor, size) = [1, 2, 4, 8]
            .into_iter()
            .find_map(|factor| {
                let size = Size::new(shown.width.div_ceil(factor), shown.height.div_ceil(factor))?;
                Some((factor, size))
            })
            .ok_or_else(too_large)?;
        if factor > 1 && width as usize * height as usize / PIXELS_PER_BYTE > color.stream.len() {
            return Err(format!("it has too few bytes for a picture of {width}x{height}"));
        }
        let turn = orientation(file.owned(primary));
        let alpha = if let Some(id) = file.alpha {
            if let Some(body) = file.property(id, b"clap")
                && aperture(body, width, height) != Some(shown)
            {
                return Err(damaged());
            }
            if file.owned(id).any(|(kind, _)| matches!(kind, b"irot" | b"imir"))
                && orientation(file.owned(id)) != turn
            {
                return Err(damaged());
            }
            let tiles = file.grids.remove(&id).unwrap_or_default();
            Some(Layer::read(&file, id, tiles, Some(&color))?)
        } else {
            None
        };
        let (colors, profile) = colors(file.owned(primary).chain(file.owned(first)));
        let Colors { matrix, range } = colors;
        let how = if factor == 1 { "bicubic" } else { "area" };
        let resize = format!(
            "crop={}:{}:{}:{}:exact=1,scale={}:{}:flags={how}+accurate_rnd+full_chroma_int",
            shown.width, shown.height, shown.left, shown.top, size.width, size.height
        );
        let check = if alpha.is_some() {
            format!("trim=end_frame={},", color.count() + 1)
        } else {
            String::new()
        };
        let mut filter = format!(
            "[0:v:0]{check}split[coded][seen];[coded]tile={columns}x{rows},{resize}\
             :in_color_matrix={matrix}:in_range={range},format=rgb24"
        );
        let format = if let Some(mask) = &alpha {
            filter.push_str(&format!(
                ",setpts=PTS-STARTPTS[color];[1:v:0]trim=end_frame={},split[mask][checked];\
                 [mask]tile={}x{},{resize}:in_range=full:out_range=full,format=gray,\
                 setpts=PTS-STARTPTS[alpha];[color][alpha]alphamerge,format=rgba",
                mask.count() + 1,
                mask.columns,
                mask.rows
            ));
            ColorType::Rgba8
        } else {
            ColorType::Rgb8
        };
        filter.push_str("[joined]");
        let canvas = Canvas { size, pixels: Vec::new(), profile, orientation: turn, format };
        Ok(Self { color, alpha, premultiplied: file.premultiplied, filter, canvas })
    }

    fn decode(self) -> Result<Media, String> {
        let Codec { name, demuxer, decoders, .. } = self.color.codec;
        let decoder = process::decoder(name, decoders)?;
        let failed = || format!("its {name} picture wasn't decoded");
        let mut canvas = self.canvas;
        let mut command = process::command();
        let mut inputs = Vec::new();
        for layer in std::iter::once(&self.color).chain(&self.alpha) {
            let mut input = NamedTempFile::new().map_err(|_| failed())?;
            input.write_all(&layer.stream).map_err(|_| failed())?;
            if !inputs.is_empty() {
                command.args(["-protocol_whitelist", "file", "-max_streams", "8"]);
            }
            let (width, height) = layer.tile;
            let most =
                u64::from(width.next_multiple_of(128)) * u64::from(height.next_multiple_of(128));
            command
                .args(["-max_pixels", &most.to_string()])
                .args(["-codec_whitelist", decoder, "-threads", "1"])
                .args(["-f", demuxer, "-c:v", decoder])
                .arg("-i")
                .arg(input.path());
            inputs.push(input);
        }
        command
            .args(["-filter_complex_threads", "1", "-filter_complex", &self.filter])
            .args(["-map", "[joined]", "-frames:v", "1", "-threads", "1"])
            .args(["-c:v", "rawvideo", "-f", "rawvideo", "pipe:1"])
            .args(["-map", "[seen]"]);
        if self.alpha.is_some() {
            command.args(["-map", "[checked]"]);
        } else {
            command.args(["-frames:v", &self.color.count().to_string()]);
        }
        command.args(["-fps_mode", "passthrough", "-f", "framecrc", "pipe:2"]);
        let bytes = canvas.size.bytes / 4 * usize::from(canvas.format.bytes_per_pixel());
        let (pixels, seen) = process::run(
            command,
            move |output| read_bounded(output, bytes).filter(|pixels| pixels.len() == bytes),
            |info| read_bounded(info, MAX_INFO),
        )
        .ok_or_else(failed)?;
        let seen = String::from_utf8(seen).map_err(|_| failed())?;
        if !self.color.complete(&seen, 0) || self.alpha.is_some_and(|mask| !mask.complete(&seen, 1))
        {
            return Err(failed());
        }
        canvas.pixels = pixels.ok_or_else(failed)?;
        if self.premultiplied {
            unpremultiply(&mut canvas.pixels);
        }
        Media::photo(canvas).ok_or_else(failed)
    }
}

const UNPREMULTIPLY: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut alpha = 1usize;
    while alpha < 256 {
        table[alpha] = ((255 * (1 << 16)) + alpha - 1) as u32 / alpha as u32;
        alpha += 1;
    }
    table
};

fn unpremultiply_pixel([r, g, b, a]: &mut [u8; 4]) {
    let scale = UNPREMULTIPLY[usize::from(*a)];
    *r = ((u32::from(*r) * scale + 32_768) >> 16).min(255) as u8;
    *g = ((u32::from(*g) * scale + 32_768) >> 16).min(255) as u8;
    *b = ((u32::from(*b) * scale + 32_768) >> 16).min(255) as u8;
}

fn unpremultiply(pixels: &mut [u8]) {
    let (groups, rest) = pixels.as_chunks_mut::<32>();
    for group in groups {
        let (chunk, _) = group.as_chunks_mut::<4>();
        let mut all_opaque = 255u8;
        for pixel in chunk.iter() {
            all_opaque &= pixel[3];
        }
        if all_opaque == 255 {
            continue;
        }
        for pixel in chunk {
            unpremultiply_pixel(pixel);
        }
    }
    for pixel in rest.as_chunks_mut::<4>().0 {
        unpremultiply_pixel(pixel);
    }
}

fn grid(bytes: &[u8]) -> Option<(u32, u32, u32, u32)> {
    let mut fields = Fields(bytes);
    let (version, flags) = (fields.number(1)?, fields.number(1)?);
    let rows = u32::try_from(fields.number(1)?).ok()? + 1;
    let columns = u32::try_from(fields.number(1)?).ok()? + 1;
    let is_long = flags & 1 == 1;
    let (width, height) = (fields.short_or_long(is_long)?, fields.short_or_long(is_long)?);
    (version == 0).then_some((columns, rows, width, height))
}

struct Canvas {
    size: Size,
    pixels: Vec<u8>,
    profile: Option<Vec<u8>>,
    orientation: Orientation,
    format: ColorType,
}

impl ImageDecoder for Canvas {
    fn dimensions(&self) -> (u32, u32) {
        (self.size.width, self.size.height)
    }

    fn color_type(&self) -> ColorType {
        self.format
    }

    fn icc_profile(&mut self) -> ImageResult<Option<Vec<u8>>> {
        Ok(self.profile.take())
    }

    fn orientation(&mut self) -> ImageResult<Orientation> {
        Ok(self.orientation)
    }

    fn read_image(self, out: &mut [u8]) -> ImageResult<()> {
        out.copy_from_slice(&self.pixels);
        Ok(())
    }

    fn read_image_boxed(self: Box<Self>, out: &mut [u8]) -> ImageResult<()> {
        (*self).read_image(out)
    }
}

#[cfg(test)]
mod tests;
