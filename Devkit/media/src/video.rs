use super::{
    MAX_DURATION, MAX_FRAMES, MAX_INFO, MAX_PIXELS, Media, SECOND, Size, Source, frames::Frames,
    premultiply, process, read_bounded,
};
use ffmpeg_sidecar::command::FfmpegCommand;
use std::{
    io::{BufRead, BufReader, Read, Write},
    ops::Range,
    process::{ChildStderr, ChildStdout},
    sync::{
        Arc, LazyLock, Mutex, OnceLock, Weak,
        mpsc::{Receiver, Sender, SyncSender, channel, sync_channel},
    },
    thread,
    time::{Duration, Instant},
};
use tempfile::NamedTempFile;

const MAX_CLIP_FRAMES: usize = 18_000;
const MAX_TIMELINE: usize = 2 << 20;
const MAX_SKIP: usize = 60;
const MIN_SHOWN: usize = 16;
const MAX_REORDERED: usize = 16;
const KEY_FRAME: u32 = 1;
const DISCARDED: u32 = 4;
const MOST_STREAMS: &str = "32";
const IDLE: Duration = Duration::from_secs(2);

struct Input {
    file: NamedTempFile,
    demuxer: &'static str,
    decoder: &'static str,
    is_fragmented: bool,
    is_plain_hd: bool,
    likely_streamed: bool,
}

pub(super) fn boxes(mut data: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    std::iter::from_fn(move || {
        let (kind, rest) = (data.get(4..8)?, data);
        let (head, size) = match u32::from_be_bytes(*data.first_chunk()?) {
            0 => (8, data.len()),
            1 => {
                let long = u64::from_be_bytes(*data.get(8..)?.first_chunk()?);
                (16, usize::try_from(long).ok()?)
            }
            size => (8, size as usize),
        };
        let body = rest.get(head..size.min(rest.len()))?;
        data = rest.get(size..).unwrap_or_default();
        Some((kind, body))
    })
}

fn has_fragments(data: &[u8]) -> bool {
    boxes(data).any(|(kind, _)| kind == b"moof")
}

fn inside<'a>(data: &'a [u8], name: &'static [u8]) -> impl Iterator<Item = &'a [u8]> {
    boxes(data).filter_map(move |(kind, body)| (kind == name).then_some(body))
}

fn video_table(data: &[u8]) -> Option<&[u8]> {
    let media = inside(data, b"moov")
        .flat_map(|body| inside(body, b"trak"))
        .flat_map(|body| inside(body, b"mdia"))
        .find(|body| inside(body, b"hdlr").any(|body| body.get(8..12) == Some(b"vide")))?;
    inside(media, b"minf")
        .flat_map(|body| inside(body, b"stbl"))
        .next()
}

fn video_entry(table: &[u8]) -> Option<(&[u8], &[u8])> {
    let table = inside(table, b"stsd").next()?;
    boxes(table.get(8..)?).next()
}

fn video_properties(table: &[u8]) -> Option<(bool, bool)> {
    let (_, entry) = video_entry(table)?;
    let &[a, b, c, d] = entry.get(24..)?.first_chunk()?;
    let (width, height) = (u16::from_be_bytes([a, b]), u16::from_be_bytes([c, d]));
    let details = || boxes(entry.get(78..).unwrap_or_default());
    let plain_hd = (width >= 1280 || height > 576)
        && !details().any(|(kind, body)| kind == b"colr" && names_matrix(body));
    if details().any(|(kind, body)| kind == b"pasp" && body.get(..4) != body.get(4..8)) {
        return Some((plain_hd, false));
    }
    let samples = inside(table, b"stsz")
        .next()
        .and_then(|sizes| sizes.get(8..)?.first_chunk())
        .map_or(0, |count| u32::from_be_bytes(*count) as usize);
    let streamed =
        Size::new(width.into(), height.into()).is_some_and(|size| !Frames::new(size).fits(samples));
    Some((plain_hd, streamed))
}

fn names_matrix(color: &[u8]) -> bool {
    matches!(color, [b'n', b'c', b'l', b'c' | b'x', _, _, _, _, a, b, ..] if [*a, *b] != [0, 2])
}

impl Input {
    fn new(data: &[u8], demuxer: &'static str, decoder: &'static str) -> Option<Self> {
        let mut file = NamedTempFile::new().ok()?;
        file.write_all(data).ok()?;
        let (is_plain_hd, likely_streamed) = if demuxer == "mov" {
            video_table(data)
                .and_then(video_properties)
                .unwrap_or_default()
        } else {
            (false, false)
        };
        Some(Self {
            file,
            demuxer,
            decoder,
            is_fragmented: demuxer == "mov" && has_fragments(data),
            is_plain_hd,
            likely_streamed,
        })
    }

    fn source(&self, from: Option<i64>, frames: usize) -> FfmpegCommand {
        let mut command = process::command();
        command
            .args(["-max_pixels", &MAX_PIXELS.to_string()])
            .args(["-max_streams", MOST_STREAMS])
            .args(["-codec_whitelist", self.decoder, "-threads", "1"])
            .args(["-f", self.demuxer, "-c:v", self.decoder]);
        if self.is_plain_hd {
            command.args(["-colorspace", "bt709"]);
        }
        if let Some(from) = from {
            command.args(["-ss", &format!("{from}us")]);
        }
        command
            .arg("-i")
            .arg(self.file.path())
            .args(["-map", "0:v:0", "-map_metadata", "-1", "-threads", "1"])
            .args(["-frames:v", &frames.to_string()]);
        command
    }

    fn pictures(&self, from: Option<i64>, frames: usize) -> FfmpegCommand {
        let mut command = self.source(from, frames);
        command.args(["-vf", "scale=round(iw*sar):ih"]).args([
            "-fps_mode",
            "passthrough",
            "-enc_time_base",
            "1:1000000",
        ]);
        command
    }

    fn command(&self, from: Option<i64>, frames: usize) -> FfmpegCommand {
        let mut command = self.pictures(from, frames);
        command.args(["-pix_fmt", "rgba", "-c:v", "rawvideo"]);
        command
    }

    fn open(self) -> Option<Media> {
        if !self.is_fragmented {
            if let Some((full, frames, live)) = self.preview() {
                if frames.len() == full.starts.len() {
                    return Media::animation(full.starts, full.duration, frames);
                }
                if frames.fits(full.starts.len()) {
                    return self.cached(full, Some(frames), live);
                }
                return self.streamed(full);
            }
        }
        self.open_whole()
    }

    fn preview(&self) -> Option<(Timeline, Frames, Option<Player>)> {
        if self.likely_streamed
            && let Some(full) = self.streamed_timeline()
        {
            let frames = Frames::new(full.size);
            return Some((full, frames, None));
        }
        let mut command = self.command(None, MAX_CLIP_FRAMES + 1);
        command.args([
            "-f",
            "tee",
            "[f=framecrc:flush_packets=1]pipe:2|[f=rawvideo]pipe:1",
        ]);
        let (prefix, packets) = thread::scope(|scope| {
            let packets = scope.spawn(|| packet_times(&self.packets()?));
            let prefix = (|| {
                let (send_size, recv_size) = sync_channel(1);
                let (live, recv_info) =
                    process::Frames::start_with_info(command, move |info, send_bytes| {
                        read_preview_info(info, send_size, send_bytes)
                    })?;
                let mut frames = Frames::new(recv_size.recv_timeout(process::DEADLINE).ok()?);
                for _ in 0..MIN_SHOWN {
                    let Some(frame) = live.next() else {
                        break;
                    };
                    frames.push(frame)?;
                }
                let info = recv_info.recv_timeout(process::DEADLINE).ok()??;
                Some((frames, info, live))
            })();
            (prefix, packets.join().ok().flatten())
        });
        let (frames, info, live) = prefix?;
        let shown = timeline(&info, MIN_SHOWN)?;
        let full = packet_timeline(packets?, &shown)?;
        if shown.starts.len() != frames.len() || full.duration > MAX_DURATION {
            return None;
        }
        if frames.len() < MIN_SHOWN || frames.len() == full.starts.len() {
            if frames.len() != full.starts.len() {
                return None;
            }
            live.finish()?;
            return Some((full, frames, None));
        }
        let player = frames.fits(full.starts.len()).then(|| Player {
            frames: live,
            next: MIN_SHOWN,
            pixels: Vec::new(),
            used: Instant::now(),
        });
        Some((full, frames, player))
    }

    fn streamed_timeline(&self) -> Option<Timeline> {
        let mut command = self.pictures(None, MIN_SHOWN);
        command.args(["-c:v", "wrapped_avframe"]);
        let (info, packets) = thread::scope(|scope| {
            let packets = scope.spawn(|| packet_times(&self.packets()?));
            (listed(command), packets.join().ok().flatten())
        });
        let shown = timeline(&info?, MIN_SHOWN)?;
        let full = packet_timeline(packets?, &shown)?;
        (shown.starts.len() == full.starts.len().min(MIN_SHOWN)
            && !Frames::new(shown.size).fits(full.starts.len())
            && full.duration <= MAX_DURATION)
            .then_some(full)
    }

    fn open_whole(self) -> Option<Media> {
        let count = Arc::new(OnceLock::new());
        let (whole, packets) = thread::scope(|scope| {
            let packets = scope.spawn(|| {
                let packets = packet_times(&self.packets()?)?;
                let _ = count.set(packets.times.len());
                Some(packets)
            });
            let whole = self.whole(Arc::clone(&count), MAX_FRAMES + 1);
            (whole, packets.join().ok().flatten())
        });
        let (frames, info) = whole?;
        if let Some(frames) = frames {
            return from_streams(&info, frames);
        }
        let shown = timeline(info.get(..=info.rfind('\n')?)?, MAX_CLIP_FRAMES)?;
        let timeline = self.timeline(packets, &shown)?;
        self.streamed(timeline)
    }

    fn timeline(&self, packets: Option<Packets>, shown: &Timeline) -> Option<Timeline> {
        packets
            .and_then(|packets| packet_timeline(packets, shown))
            .or_else(|| timeline(&self.decoded()?, MAX_CLIP_FRAMES))
    }

    fn whole(&self, count: Arc<OnceLock<usize>>, limit: usize) -> Option<(Option<Frames>, String)> {
        let mut command = self.command(None, limit);
        command.args([
            "-f",
            "tee",
            "[f=framecrc:flush_packets=1]pipe:2|[f=rawvideo]pipe:1",
        ]);
        let (send, size) = channel();
        let (frames, info) = process::run(
            command,
            move |output| read_frames(output, size, &count),
            |info| read_info(info, send),
        )?;
        Some((frames, String::from_utf8(info).ok()?))
    }

    fn packets(&self) -> Option<String> {
        let mut command = self.source(None, MAX_CLIP_FRAMES + 1);
        command.args(["-c:v", "copy"]);
        listed(command)
    }

    fn decoded(&self) -> Option<String> {
        listed(self.command(None, MAX_CLIP_FRAMES + 1))
    }

    fn streamed(self, timeline: Timeline) -> Option<Media> {
        self.cached(timeline, None, None)
    }

    fn cached(
        self,
        timeline: Timeline,
        cache: Option<Frames>,
        live: Option<Player>,
    ) -> Option<Media> {
        let Timeline {
            size,
            first,
            starts,
            duration,
            preroll,
        } = timeline;
        if duration > MAX_DURATION {
            return None;
        }
        let has_live = live.is_some();
        let player = Arc::new(Mutex::new(live));
        if has_live {
            track_seat(&player)?;
            leave_unless_played(&player);
        }
        Some(Media {
            size,
            starts,
            duration,
            source: Source::Clip(Clip {
                input: self,
                first,
                preroll,
                player,
                cache: cache.map(|frames| Mutex::new(Some(frames))),
            }),
        })
    }
}

fn listed(mut command: FfmpegCommand) -> Option<String> {
    command.args(["-f", "framecrc", "pipe:1"]);
    let (info, _) = process::run(
        command,
        |output| read_bounded(output, MAX_TIMELINE),
        |info| read_bounded(info, MAX_INFO),
    )?;
    String::from_utf8(info?).ok()
}

pub(super) fn decode(data: &[u8], demuxer: &'static str, decoder: &'static str) -> Option<Media> {
    Input::new(data, demuxer, decoder)?.open()
}

pub(super) fn film(data: &[u8]) -> Result<Media, String> {
    let kind = video_table(data)
        .and_then(video_entry)
        .map_or(&[][..], |(kind, _)| kind);
    let (codec, decoder) = match kind {
        b"hvc1" | b"hev1" | b"dvh1" | b"dvhe" => ("HEVC", process::decoder("HEVC", &["hevc"])?),
        b"av01" => ("AV1", process::decoder("AV1", &["libdav1d", "libaom-av1"])?),
        _ => ("H.264", "h264"),
    };
    decode(data, "mov", decoder).ok_or_else(|| match kind {
        b"" => "no video track was found in it".into(),
        _ if codec != "H.264" || matches!(kind, b"avc1" | b"avc3" | b"dva1" | b"dvav") => {
            format!("its {codec} video wasn't decoded")
        }
        other => format!(
            "its video codec is {}, and only H.264, HEVC and AV1 are read",
            other.escape_ascii()
        ),
    })
}

struct Player {
    frames: process::Frames,
    next: usize,
    pixels: Vec<u8>,
    used: Instant,
}

type Seat = Mutex<Option<Player>>;

static SEATS: LazyLock<Mutex<Vec<Weak<Seat>>>> = LazyLock::new(Default::default);

pub(super) struct Clip {
    input: Input,
    first: i64,
    preroll: Vec<Range<i64>>,
    player: Arc<Seat>,
    cache: Option<Mutex<Option<Frames>>>,
}

impl Clip {
    pub(super) fn render(&self, index: usize, starts: &[u64], out: &mut [u8]) -> Option<()> {
        if let Some(cache) = &self.cache {
            let mut cache = cache.lock().ok()?;
            if let Some(frames) = cache.as_mut() {
                if index < frames.len() + MAX_SKIP {
                    if self.fill(frames, index, starts).is_some() {
                        frames.render(index, out);
                        return Some(());
                    }
                    *cache = None;
                }
            }
        }
        self.show(index, starts, out.len(), |pixels| {
            out.copy_from_slice(pixels);
        })
    }

    pub(super) fn take(&self, index: usize, starts: &[u64], bytes: usize) -> Option<Vec<u8>> {
        if let Some(cache) = &self.cache {
            let mut cache = cache.lock().ok()?;
            if let Some(frames) = cache.as_mut() {
                if index < frames.len() + MAX_SKIP {
                    if self.fill(frames, index, starts).is_some() {
                        return Some(frames.take(index));
                    }
                    *cache = None;
                }
            }
        }
        self.show(index, starts, bytes, std::mem::take)
    }

    fn fill(&self, frames: &mut Frames, index: usize, starts: &[u64]) -> Option<()> {
        if index < frames.len() {
            return Some(());
        }
        while frames.len() <= index {
            let pixels = self.show(frames.len(), starts, frames.size.bytes, std::mem::take)?;
            let _ = frames.push_premultiplied(pixels)?;
        }
        if frames.len() == starts.len() {
            self.player.lock().ok()?.take();
            let size = frames.size;
            *frames = std::mem::replace(frames, Frames::new(size)).finish();
        }
        Some(())
    }

    fn show<T>(
        &self,
        index: usize,
        starts: &[u64],
        bytes: usize,
        hand: impl FnOnce(&mut Vec<u8>) -> T,
    ) -> Option<T> {
        let mut seat = self.player.lock().ok()?;
        let near = seat.as_ref().is_some_and(|player| {
            let first = player.next + usize::from(player.pixels.is_empty());
            (first..=player.next + MAX_SKIP).contains(&(index + 1))
        });
        let mut player = match seat.take() {
            Some(player) if near => player,
            _ => self.start(index, starts, bytes)?,
        };
        while player.next <= index {
            player.pixels = player.frames.next()?;
            player.next += 1;
            if player.next > index && self.input.decoder == "libvpx-vp9" {
                premultiply(&mut player.pixels);
            }
        }
        let shown = hand(&mut player.pixels);
        player.used = Instant::now();
        *seat = Some(player);
        Some(shown)
    }

    fn before_key_frame(&self, index: usize, starts: &[u64]) -> Option<u64> {
        if self.preroll.is_empty() || self.input.demuxer != "mov" || index == 0 {
            return None;
        }
        let target = self.first + starts[index] as i64;
        let next = self.preroll.partition_point(|range| range.end <= target);
        let range = self.preroll.get(next)?;
        if !range.contains(&target) {
            return None;
        }
        let before = starts.partition_point(|&at| self.first + (at as i64) < range.start);
        Some(starts[before.saturating_sub(1)])
    }

    fn start(&self, index: usize, starts: &[u64], bytes: usize) -> Option<Player> {
        track_seat(&self.player)?;
        let shown = index
            .checked_sub(1)
            .map(|before| starts[index] - (starts[index] - starts[before]) / 4);
        let earlier = shown
            .filter(|_| self.input.is_fragmented)
            .map(|_| starts[index.saturating_sub(MAX_REORDERED)])
            .or_else(|| self.before_key_frame(index, starts));
        let from = earlier.or(shown).map(|from| self.first + from as i64);
        let mut command = self.input.command(from, starts.len() - index);
        if let Some((from, shown)) = earlier.zip(shown) {
            command.args(["-ss", &format!("{}us", shown - from)]);
        }
        command.args(["-f", "rawvideo", "pipe:1"]);
        Some(Player {
            frames: process::Frames::start(command, bytes)?,
            next: index,
            pixels: Vec::new(),
            used: Instant::now(),
        })
    }
}

fn track_seat(current: &Arc<Seat>) -> Option<()> {
    let mut seats = SEATS.lock().ok()?;
    seats.retain(|seat| {
        let Some(seat) = seat.upgrade() else {
            return false;
        };
        if Arc::ptr_eq(&seat, current) {
            return false;
        }
        let Ok(mut player) = seat.try_lock() else {
            return true;
        };
        player.take_if(|player| player.used.elapsed() > IDLE);
        player.is_some()
    });
    seats.push(Arc::downgrade(current));
    Some(())
}

fn leave_unless_played(seat: &Arc<Seat>) {
    let waiting = Arc::downgrade(seat);
    let leave = move || {
        thread::sleep(IDLE + IDLE / 4);
        if let Some(seat) = waiting.upgrade()
            && let Ok(mut player) = seat.lock()
        {
            player.take_if(|player| player.used.elapsed() > IDLE);
        }
    };
    let _ = thread::Builder::new().spawn(leave);
}

fn read_preview_info(
    info: &mut BufReader<ChildStderr>,
    send_size: SyncSender<Size>,
    send_bytes: SyncSender<usize>,
) -> Option<String> {
    let mut lines = Vec::new();
    let mut sent_size = false;
    let mut shown = 0;
    while shown < MIN_SHOWN {
        let start = lines.len();
        let limit = MAX_INFO.checked_sub(start)?;
        if limit == 0 {
            return None;
        }
        let read = info
            .by_ref()
            .take(limit as u64)
            .read_until(b'\n', &mut lines)
            .ok()?;
        if read == 0 {
            break;
        }
        if lines.last() != Some(&b'\n') && lines.len() == MAX_INFO {
            return None;
        }
        let line = std::str::from_utf8(&lines[start..]).ok()?;
        if !sent_size && let Some(found) = dimensions(line) {
            let _ = send_bytes.send(found.bytes);
            let _ = send_size.send(found);
            sent_size = true;
        }
        if !line.starts_with('#') && !line.trim().is_empty() {
            shown += 1;
        }
    }
    String::from_utf8(lines).ok()
}

struct Timeline {
    preroll: Vec<Range<i64>>,
    size: Size,
    first: i64,
    starts: Vec<u64>,
    duration: u64,
}

impl Timeline {
    fn new(size: Size, times: &[(i64, u64)]) -> Option<Self> {
        let &(first, _) = times.first()?;
        let mut starts = Vec::with_capacity(times.len());
        for (time, _) in times {
            let start = u64::try_from(time.checked_sub(first)?).ok()?;
            if starts.last().is_some_and(|&previous| start <= previous) {
                return None;
            }
            starts.push(start);
        }
        let (&last, &(_, mut delay)) = (starts.last()?, times.last()?);
        if delay <= 1 {
            delay = starts
                .iter()
                .rev()
                .nth(1)
                .map_or(SECOND / 30, |&prev| last - prev);
        }
        Some(Self {
            size,
            first,
            starts,
            duration: last.checked_add(delay)?,
            preroll: Vec::new(),
        })
    }
}

fn read_info(info: ChildStderr, size: Sender<Size>) -> Option<Vec<u8>> {
    let mut info = BufReader::new(info);
    let mut header = Vec::new();
    loop {
        let start = header.len();
        let mut line = info.by_ref().take((MAX_INFO - start) as u64);
        if line.read_until(b'\n', &mut header).ok()? == 0 {
            break;
        }
        if let Some(found) = dimensions(std::str::from_utf8(&header[start..]).ok()?) {
            size.send(found).ok()?;
            break;
        }
    }
    drop(size);
    read_bounded(header.as_slice().chain(info), MAX_INFO)
}

fn read_frames(
    mut output: ChildStdout,
    size: Receiver<Size>,
    count: &OnceLock<usize>,
) -> Option<Frames> {
    let mut frames = Frames::new(size.recv().ok()?);
    let mut frame = Vec::new();
    for shown in 0.. {
        frame.clear();
        let mut input = output.by_ref().take(frames.size.bytes as u64);
        let read = input.read_to_end(&mut frame).ok()?;
        if count.get().is_some_and(|&count| !frames.fits(count)) {
            if read == 0 || shown >= MIN_SHOWN {
                return None;
            }
            continue;
        }
        if read == 0 {
            return Some(frames);
        }
        frame = frames.push(frame)?;
    }
    None
}

fn dimensions(info: &str) -> Option<Size> {
    let dimensions = info
        .lines()
        .find_map(|line| line.strip_prefix("#dimensions 0: "))?;
    let (w, h) = dimensions.split_once('x')?;
    Size::new(w.parse().ok()?, h.parse().ok()?)
}

fn from_streams(info: &str, frames: Frames) -> Option<Media> {
    let timeline = timeline(info, MAX_FRAMES)?;
    Media::animation(timeline.starts, timeline.duration, frames)
}

fn timeline(info: &str, limit: usize) -> Option<Timeline> {
    let size = dimensions(info)?;
    if !info.lines().any(|line| line == "#tb 0: 1/1000000") {
        return None;
    }
    let wrapped = info
        .lines()
        .any(|line| line == "#codec_id 0: wrapped_avframe");
    let mut times = Vec::new();
    for line in info.lines().filter(|s| !s.starts_with('#')) {
        let mut fields = line.split(',').map(str::trim);
        if fields.next()? != "0" || times.len() >= limit {
            return None;
        }
        let start = fields.nth(1)?.parse().ok()?;
        let delay = fields.next()?.parse().ok()?;
        let bytes = fields.next()?.parse::<usize>().ok()?;
        if bytes == 0 || !wrapped && bytes != size.bytes {
            return None;
        }
        times.push((start, delay));
    }
    Timeline::new(size, &times)
}

#[cfg_attr(test, derive(Clone))]
struct Packets {
    times: Vec<(i64, u64)>,
    preroll: Vec<Range<i64>>,
}

fn gcd_u64(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

#[derive(Clone, Copy)]
enum Scaler {
    ZeroTicks,
    Direct(i64),
    Rational { scale: u64, ticks: u64, half: u64 },
}

impl Scaler {
    fn new(seconds: u32, ticks: u32) -> Self {
        if ticks == 0 {
            return Self::ZeroTicks;
        }
        let scale = u64::from(seconds) * (SECOND as u64);
        let ticks = u64::from(ticks);
        if scale.is_multiple_of(ticks) {
            return Self::Direct((scale / ticks) as i64);
        }
        let g = if ticks.is_multiple_of(2) {
            gcd_u64(scale, ticks / 2)
        } else {
            1
        };
        Self::Rational {
            scale: scale / g,
            ticks: ticks / g,
            half: (ticks / 2) / g,
        }
    }

    #[inline]
    fn micros(self, time: i64) -> Option<i64> {
        match self {
            Self::ZeroTicks => None,
            Self::Direct(factor) => time.checked_mul(factor),
            Self::Rational { scale, ticks, half } => {
                if time == 0 {
                    return Some(0);
                }
                let neg = time < 0;
                let mag = time.unsigned_abs();
                let num = match mag.checked_mul(scale).and_then(|s| s.checked_add(half)) {
                    Some(n) => u128::from(n / ticks),
                    None => {
                        (u128::from(mag) * u128::from(scale) + u128::from(half))
                            / u128::from(ticks)
                    }
                };
                if neg {
                    if num == (i64::MAX as u128) + 1 {
                        Some(i64::MIN)
                    } else {
                        i64::try_from(num).ok().map(|v| -v)
                    }
                } else {
                    i64::try_from(num).ok()
                }
            }
        }
    }
}

#[inline]
fn trim_space(mut bytes: &[u8]) -> &[u8] {
    while let Some(&b) = bytes.first() {
        if b != b' ' {
            break;
        }
        bytes = &bytes[1..];
    }
    while let Some(&b) = bytes.last() {
        if b != b' ' {
            break;
        }
        bytes = &bytes[..bytes.len() - 1];
    }
    bytes
}

#[inline]
fn next_field<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    if rest.is_empty() {
        return None;
    }
    match rest.iter().position(|&b| b == b',') {
        Some(pos) => {
            let field = &rest[..pos];
            *rest = &rest[pos + 1..];
            Some(field)
        }
        None => {
            let field = *rest;
            *rest = &[];
            Some(field)
        }
    }
}

#[inline]
fn parse_i64_fast(field: &[u8]) -> Option<i64> {
    let bytes = trim_space(field);
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() || digits.len() > 18 {
        return std::str::from_utf8(field).ok()?.trim().parse().ok();
    }
    let mut val = 0i64;
    for &b in digits {
        let d = b.wrapping_sub(b'0');
        if d > 9 {
            return std::str::from_utf8(field).ok()?.trim().parse().ok();
        }
        val = val * 10 + i64::from(d);
    }
    Some(if neg { -val } else { val })
}

#[inline]
fn parse_flags_fast(mut rest: &[u8]) -> Option<u32> {
    while let Some(field) = next_field(&mut rest) {
        let field = trim_space(field);
        if let Some(hex) = field.strip_prefix(b"F=0x") {
            if hex.is_empty() || hex.len() > 8 {
                return u32::from_str_radix(std::str::from_utf8(hex).ok()?.trim(), 16).ok();
            }
            let mut val = 0u32;
            for &b in hex {
                let digit = match b {
                    b'0'..=b'9' => b - b'0',
                    b'a'..=b'f' => b - b'a' + 10,
                    b'A'..=b'F' => b - b'A' + 10,
                    _ => {
                        return u32::from_str_radix(std::str::from_utf8(hex).ok()?.trim(), 16).ok();
                    }
                };
                val = val << 4 | u32::from(digit);
            }
            return Some(val);
        }
        if field.first().is_some_and(|&b| b < b' ' || b > b'~')
            && let Some(hex) = std::str::from_utf8(field)
                .ok()?
                .trim()
                .strip_prefix("F=0x")
        {
            return u32::from_str_radix(hex, 16).ok();
        }
    }
    Some(KEY_FRAME)
}

fn packet_times(info: &str) -> Option<Packets> {
    let (seconds, ticks) = info
        .lines()
        .find_map(|line| line.strip_prefix("#tb 0: "))?
        .split_once('/')?;
    let (seconds, ticks): (u32, u32) = (seconds.parse().ok()?, ticks.parse().ok()?);
    let scaler = Scaler::new(seconds, ticks);
    let capacity = (info.len() / 40).min(MAX_CLIP_FRAMES);
    let mut times = Vec::with_capacity(capacity);
    let mut preroll = Vec::new();
    let mut has_leading_pictures = false;
    for line in info.lines() {
        let bytes = line.as_bytes();
        if bytes.first() == Some(&b'#') {
            continue;
        }
        let mut rest = bytes;
        let stream = trim_space(next_field(&mut rest)?);
        if stream != b"0" && std::str::from_utf8(stream).ok()?.trim() != "0" {
            return None;
        }
        if times.len() >= MAX_CLIP_FRAMES {
            return None;
        }
        let decode = next_field(&mut rest)?;
        let start = next_field(&mut rest)?;
        let delay = next_field(&mut rest)?;
        let flags = parse_flags_fast(rest)?;
        if flags & DISCARDED != 0 {
            continue;
        }
        let start = scaler.micros(parse_i64_fast(start)?)?;
        if flags & KEY_FRAME != 0
            && let Some(decode) = parse_i64_fast(decode).and_then(|d| scaler.micros(d))
            && decode < start
        {
            preroll.push(decode..start);
        } else if preroll.last().is_some_and(|key| start < key.end) {
            has_leading_pictures = true;
        }
        let delay = u64::try_from(scaler.micros(parse_i64_fast(delay)?)?).ok()?;
        times.push((start, delay));
    }
    times.sort_unstable();
    if !has_leading_pictures && !preroll.is_empty() && times.len() >= 2 {
        let step = times[1].0.abs_diff(times[0].0);
        if times
            .windows(2)
            .all(|pair| pair[1].0.abs_diff(pair[0].0).abs_diff(step) <= 1)
        {
            preroll.clear();
        }
    }
    preroll.sort_unstable_by_key(|range| range.end);
    Some(Packets { times, preroll })
}

fn packet_timeline(packets: Packets, shown: &Timeline) -> Option<Timeline> {
    let mut timeline = Timeline::new(shown.size, &packets.times)?;
    timeline.preroll = packets.preroll;
    (timeline.first == shown.first && timeline.starts.starts_with(&shown.starts))
        .then_some(timeline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_OUTPUT;

    fn black(count: usize) -> Frames {
        let mut frames = Frames::new(Size::new(1, 1).unwrap());
        for _ in 0..count {
            frames.push(vec![0; 4]).unwrap();
        }
        frames
    }

    #[test]
    fn variable_pts_and_malformed_output() {
        let header = "#dimensions 0: 1x1\n#tb 0: 1/1000000\n";
        let valid = format!("{header}0,0,90,10,4,0\n0,0,100,35,4,0\n0,0,135,25,4,0");
        let media = from_streams(&valid, black(3)).unwrap();
        assert_eq!(media.starts, [0, 10, 45]);
        assert_eq!(media.duration, 70);
        assert!(from_streams(&valid, black(2)).is_none());
        for bad in [
            "",
            "0,0,0,10,4,0\n0,0,-1,10,4,0",
            "0,0,0,10,7,0",
            "0,0,-1,10,4,0\n0,0,9223372036854775807,10,4,0",
            "0,0,0,10,4,0\n0,0,5,18446744073709551615,4,0",
        ] {
            assert!(from_streams(&format!("{header}{bad}"), black(2)).is_none());
        }
    }

    #[test]
    #[cfg(unix)]
    fn a_partial_last_frame_is_refused() {
        for (bytes, count) in [("12345678", Some(2)), ("1234567", None)] {
            let mut child = std::process::Command::new("printf")
                .arg(bytes)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let (send, size) = channel();
            send.send(Size::new(1, 1).unwrap()).unwrap();
            let frames = read_frames(child.stdout.take().unwrap(), size, &OnceLock::new());
            assert_eq!(frames.map(|frames| frames.len()), count);
            child.wait().unwrap();
        }
    }

    fn decoded_timeline(input: &Input) -> Option<Timeline> {
        timeline(&input.decoded()?, MAX_CLIP_FRAMES)
    }

    fn streamed(input: Input) -> Option<Media> {
        let timeline = decoded_timeline(&input)?;
        input.streamed(timeline)
    }

    #[test]
    #[cfg(unix)]
    fn a_clip_known_to_be_long_is_not_kept() {
        for (packets, count) in [(5, Some(5)), (MAX_FRAMES, Some(5)), (MAX_FRAMES + 1, None)] {
            let mut child = std::process::Command::new("printf")
                .arg("12345678901234567890")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let (send, size) = channel();
            send.send(Size::new(1, 1).unwrap()).unwrap();
            let known = OnceLock::from(packets);
            let frames = read_frames(child.stdout.take().unwrap(), size, &known);
            assert_eq!(frames.map(|frames| frames.len()), count);
            child.wait().unwrap();
        }
    }

    fn trimmed(ticks: u32) -> Vec<u8> {
        let mut data = include_bytes!("../fixtures/long.mp4").to_vec();
        let edit = data.windows(4).position(|name| name == b"elst").unwrap() + 16;
        let start = u32::from_be_bytes(data[edit..edit + 4].try_into().unwrap()) + ticks;
        data[edit..edit + 4].copy_from_slice(&start.to_be_bytes());
        data
    }

    #[test]
    fn packets_give_the_times_of_the_decoded_frames() {
        let long = include_bytes!("../fixtures/long.mp4").to_vec();
        let (cut, uneven) = (trimmed(512 * 7), trimmed(512 * 130 + 100));
        let short = include_bytes!("../fixtures/sample.mp4").to_vec();
        let webm = include_bytes!("../fixtures/sample.webm").to_vec();
        for (data, demuxer, decoder, count) in [
            (long, "mov", "h264", 660),
            (cut, "mov", "h264", 653),
            (uneven, "mov", "h264", 529),
            (short, "mov", "h264", 5),
            (webm, "matroska", "libvpx-vp9", 5),
        ] {
            let input = Input::new(&data, demuxer, decoder).unwrap();
            let decoded = decoded_timeline(&input).unwrap();
            let packets = input
                .packets()
                .and_then(|info| packet_timeline(packet_times(&info)?, &decoded))
                .unwrap();
            assert_eq!(packets.starts.len(), count);
            assert_eq!(packets.starts, decoded.starts);
            assert_eq!(packets.first, decoded.first);
            assert_eq!(packets.duration, decoded.duration);
        }
    }

    #[test]
    fn packets_are_sorted_rounded_and_checked_against_the_shown_frames() {
        let shown = |first, starts: &[u64]| Timeline {
            preroll: Vec::new(),
            size: Size::new(1, 1).unwrap(),
            first,
            starts: starts.to_vec(),
            duration: 0,
        };
        let packets = "#tb 0: 1/90000\n#dimensions 0: 9x9\n0,-2,-3,1,70,0,F=0x5\n0,-1,0,1,9,0\n0,0,4,1,9,0,F=0x0\n0,1,1,2,9,0,F=0x0";
        let read = |shown| packet_timeline(packet_times(packets)?, &shown);
        let timeline = read(shown(0, &[0, 11])).unwrap();
        assert_eq!(timeline.starts, [0, 11, 44]);
        assert_eq!((timeline.first, timeline.duration), (0, 55));
        assert_eq!(timeline.size.bytes, 4);
        assert!(read(shown(0, &[0, 12])).is_none());
        assert!(read(shown(0, &[0, 11, 44, 55])).is_none());
        assert!(read(shown(11, &[0, 11])).is_none());
        for (from, to) in [
            ("1/90000", "1/0"),
            ("0,1,1,", "0,1,4,"),
            ("0,1,1,", "0,1,NOPTS,"),
            ("0,1,1,", "1,1,1,"),
            ("0,1,1,2,", "0,1,1,-2,"),
            ("F=0x0\n", "F=0xyz\n"),
        ] {
            assert!(packets.contains(from));
            let times = packet_times(&packets.replacen(from, to, 1));
            assert!(
                times
                    .and_then(|times| packet_timeline(times, &shown(0, &[0])))
                    .is_none()
            );
        }
    }

    #[test]
    fn a_gap_before_a_key_frame_can_need_preroll_even_in_a_closed_group() {
        let info = "#tb 0: 1/15360\n\
            0,45056,46080,512,4694,0x71761d2a,F=0x0\n\
            0,45568,46592,2048,6493,0x500886cb,F=0x0\n\
            0,46080,48640,1536,6085,0x657ad5ac,F=0x0\n\
            0,46592,50176,1024,7371,0x5a3730a3";
        let packets = packet_times(info).unwrap();
        assert_eq!(packets.preroll.len(), 1);
        assert_eq!(packets.preroll[0], 3_033_333..3_266_667);
        let input = Input::new(include_bytes!("../fixtures/long.mp4"), "mov", "h264").unwrap();
        let closed = packet_times(&input.packets().unwrap()).unwrap();
        assert!(closed.preroll.is_empty());
    }

    #[test]
    fn a_long_clip_with_a_cut_start_opens_and_plays_from_the_cut() {
        let (whole, cut) = (include_bytes!("../fixtures/long.mp4"), trimmed(512 * 7));
        let (whole, cut) = (Media::open(whole).unwrap(), Media::open(&cut).unwrap());
        assert!(matches!(cut.source, Source::Clip(_)));
        assert_eq!(cut.starts.len(), 653);
        let (mut expected, mut out) = (vec![0; whole.size.bytes], vec![0; cut.size.bytes]);
        for index in [0, 1, 300, 652, 5] {
            whole
                .render(
                    whole.starts[index + 7] as f64 / SECOND as f64,
                    &mut expected,
                )
                .unwrap();
            cut.render(cut.starts[index] as f64 / SECOND as f64, &mut out)
                .unwrap();
            assert!(out == expected, "{index}");
        }
    }

    #[test]
    fn only_packets_that_miss_the_shown_frames_are_decoded_again() {
        let data = include_bytes!("../fixtures/long.mp4");
        let input = Input::new(data, "mov", "h264").unwrap();
        let decoded = decoded_timeline(&input).unwrap();
        let shown = || {
            let times: Vec<_> = decoded.starts[..16]
                .iter()
                .map(|&at| (at as i64, 1))
                .collect();
            Timeline::new(decoded.size, &times).unwrap()
        };
        let mut packets = packet_times(&input.packets().unwrap()).unwrap();
        packets.times.pop();
        let trusted = input.timeline(Some(packets.clone()), &shown()).unwrap();
        assert_eq!(trusted.starts, decoded.starts[..659]);
        packets.times.remove(3);
        for packets in [Some(packets), None] {
            let checked = input.timeline(packets, &shown()).unwrap();
            assert_eq!(checked.starts, decoded.starts);
            assert_eq!(checked.duration, decoded.duration);
        }
    }

    fn assert_streams_like_whole(
        name: &str,
        demuxer: &'static str,
        decoder: &'static str,
        order: &[usize],
    ) {
        let data = std::fs::read(format!("fixtures/{name}")).unwrap();
        let input = Input::new(&data, demuxer, decoder).unwrap();
        let mut command = input.command(None, MAX_CLIP_FRAMES);
        command.args(["-f", "rawvideo", "pipe:1"]);
        let mut whole = process::run(
            command,
            |output| read_bounded(output, MAX_OUTPUT),
            |info| read_bounded(info, MAX_INFO),
        )
        .unwrap()
        .0
        .unwrap();
        premultiply(&mut whole);
        let clip = streamed(input).unwrap();
        let bytes = clip.size.bytes;
        assert_eq!(whole.len(), bytes * clip.starts.len());
        let mut out = vec![0; bytes];
        for index in (0..clip.starts.len()).chain(order.iter().copied()) {
            clip.render(clip.starts[index] as f64 / SECOND as f64, &mut out)
                .unwrap_or_else(|| panic!("{name} {index}"));
            assert!(
                out == whole[index * bytes..(index + 1) * bytes],
                "{name} {index}"
            );
        }
    }

    #[test]
    fn seeking_before_an_open_group_keeps_the_frames_before_the_key_frame() {
        let data = include_bytes!("../fixtures/open-gop.mp4");
        let playing = Media::open(data).unwrap();
        let seeking = Media::open(data).unwrap();
        let mut pixels = vec![0; playing.size.bytes];
        let frames: Vec<_> = playing
            .starts
            .iter()
            .map(|&start| {
                playing
                    .render(start as f64 / SECOND as f64, &mut pixels)
                    .unwrap();
                pixels.clone()
            })
            .collect();
        for index in [249, 250, 499, 498, 497, 500, 629, 0, 247, 248] {
            let time = seeking.starts[index] as f64 / SECOND as f64;
            seeking.render(time, &mut pixels).unwrap();
            assert!(pixels == frames[index], "frame {index}");
        }
    }

    #[test]
    fn a_clip_plays_the_same_frames_in_any_order() {
        assert_streams_like_whole(
            "long.mp4",
            "mov",
            "h264",
            &[0, 0, 1, 59, 400, 399, 120, 119, 658, 659, 2],
        );
        assert_streams_like_whole("sample.mp4", "mov", "h264", &[3, 1, 4, 0]);
        assert_streams_like_whole("sample.webm", "matroska", "libvpx-vp9", &[3, 1, 4, 0]);
        let order = [0, 0, 1, 29, 30, 31, 60, 59, 89, 58, 2];
        assert_streams_like_whole("hevc-long.mp4", "mov", "hevc", &order);
        assert_streams_like_whole("av1-long.mp4", "mov", "libdav1d", &order);
    }

    fn first(data: &[u8]) -> image::RgbaImage {
        let media = Media::open(data).unwrap();
        let mut out = vec![0; media.size.bytes];
        media.render(0., &mut out).unwrap();
        image::RgbaImage::from_raw(media.size.width, media.size.height, out).unwrap()
    }

    #[test]
    fn hevc_and_av1_films_are_read() {
        for (name, frames) in [
            ("hevc.mov", 6),
            ("hevc-hdr.mp4", 3),
            ("av1.mp4", 6),
            ("hevc-long.mp4", 90),
            ("av1-long.mp4", 90),
        ] {
            let data = std::fs::read(format!("fixtures/{name}")).unwrap();
            let media = Media::open(&data).expect(name);
            assert_eq!((media.size.width, media.size.height), (96, 64), "{name}");
            assert_eq!(media.starts.len(), frames, "{name}");
        }
    }

    #[test]
    fn a_turned_film_is_shown_upright() {
        let upright = first(include_bytes!("../fixtures/hevc.mov"));
        let turned = first(include_bytes!("../fixtures/hevc-turned.mov"));
        assert!(turned == image::imageops::rotate90(&upright));
    }

    #[test]
    fn a_ten_bit_film_keeps_its_colours() {
        let shown = first(include_bytes!("../fixtures/hevc-hdr.mp4"));
        let bars = [
            [230, 120, 60],
            [40, 140, 70],
            [48, 76, 204],
            [128, 128, 128],
        ];
        for (bar, color) in (0..).zip(bars) {
            let pixel = shown.get_pixel(bar * 24 + 12, 32).0;
            let apart = pixel.iter().zip(color).map(|(&a, b)| a.abs_diff(b)).max();
            assert!(apart <= Some(4), "{pixel:?} instead of {color:?}");
        }
    }

    #[test]
    fn a_film_in_an_old_quicktime_file_is_read() {
        let data = include_bytes!("../fixtures/hevc.mov");
        let mut old = [&[0, 0, 0, 8][..], b"wide", &[0, 0, 0, 12], b"free", &[0; 4]].concat();
        old.extend_from_slice(&data[old.len()..]);
        assert_eq!(Media::open(&old).unwrap().starts.len(), 6);
    }

    #[test]
    fn a_film_that_is_not_shown_says_why() {
        let reason = |data: &[u8]| film(data).err().unwrap();
        let mut other = include_bytes!("../fixtures/hevc.mov").to_vec();
        let at = other.windows(4).position(|name| name == b"hvc1").unwrap();
        other[at..at + 4].copy_from_slice(b"mp4v");
        assert_eq!(
            reason(&other),
            "its video codec is mp4v, and only H.264, HEVC and AV1 are read"
        );
        assert_eq!(
            reason(include_bytes!("../fixtures/tone.m4a")),
            "no video track was found in it"
        );
        for (name, codec) in [("hevc.mov", "HEVC"), ("av1.mp4", "AV1")] {
            let mut data = std::fs::read(format!("fixtures/{name}")).unwrap();
            let at = data.windows(4).position(|name| name == b"mdat").unwrap() + 4;
            let size = u32::from_be_bytes(data[at - 8..at - 4].try_into().unwrap()) as usize - 8;
            data[at..at + size].fill(0);
            assert_eq!(reason(&data), format!("its {codec} video wasn't decoded"));
        }
    }

    #[test]
    fn a_short_clip_caches_only_the_frames_it_needs() {
        let file = NamedTempFile::new().unwrap();
        let mut command = process::command();
        command
            .args([
                "-i",
                "fixtures/long.mp4",
                "-map",
                "0:v:0",
                "-frames:v",
                "90",
                "-c:v",
                "copy",
                "-movflags",
                "faststart",
                "-f",
                "mp4",
                "-y",
            ])
            .arg(file.path());
        let result = process::run(
            command,
            |output| read_bounded(output, MAX_INFO),
            |info| read_bounded(info, MAX_INFO),
        )
        .unwrap();
        assert!(result.0.is_some());
        let data = std::fs::read(file.path()).unwrap();
        let baseline = Input::new(&data, "mov", "h264")
            .unwrap()
            .open_whole()
            .unwrap();
        let actual = Input::new(&data, "mov", "h264").unwrap().open().unwrap();
        assert_eq!(actual.starts, baseline.starts);
        assert_eq!(actual.duration, baseline.duration);
        let Source::Clip(clip) = &actual.source else {
            panic!("expected lazy clip")
        };
        let cached = || {
            clip.cache
                .as_ref()
                .unwrap()
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .len()
        };
        assert_eq!(cached(), MIN_SHOWN);
        let last = actual.starts.len() - 1;
        assert!(last >= MIN_SHOWN + MAX_SKIP);
        let time = |index: usize| actual.starts[index] as f64 / SECOND as f64;
        let check = |index| {
            let (_, _, expected) = baseline.take(time(index), u32::MAX).unwrap();
            let (_, _, observed) = actual.take(time(index), u32::MAX).unwrap();
            assert_eq!(expected, observed, "frame {index}");
        };
        check(last);
        assert_eq!(cached(), MIN_SHOWN);
        check(MIN_SHOWN);
        assert_eq!(cached(), MIN_SHOWN + 1);
        for index in 0..actual.starts.len() {
            check(index);
        }
        assert_eq!(cached(), actual.starts.len());
        assert!(clip.player.lock().unwrap().is_none());
        for index in [last, 0, MIN_SHOWN, 1, last] {
            check(index);
        }
    }

    #[test]
    fn hevc_and_av1_clips_cache_only_the_frames_they_need() {
        for (name, decoder) in [("hevc-long.mp4", "hevc"), ("av1-long.mp4", "libdav1d")] {
            let data = std::fs::read(format!("fixtures/{name}")).unwrap();
            let baseline = Input::new(&data, "mov", decoder)
                .unwrap()
                .open_whole()
                .unwrap();
            let actual = Input::new(&data, "mov", decoder).unwrap().open().unwrap();
            assert_eq!(actual.starts, baseline.starts, "{name}");
            assert_eq!(actual.duration, baseline.duration, "{name}");
            let Source::Clip(clip) = &actual.source else {
                panic!("expected lazy clip for {name}");
            };
            let cached = || {
                clip.cache
                    .as_ref()
                    .unwrap()
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .len()
            };
            assert_eq!(cached(), MIN_SHOWN, "{name}");
            let last = actual.starts.len() - 1;
            let time = |index: usize| actual.starts[index] as f64 / SECOND as f64;
            let check = |index| {
                let (_, _, expected) = baseline.take(time(index), u32::MAX).unwrap();
                let (_, _, observed) = actual.take(time(index), u32::MAX).unwrap();
                assert_eq!(expected, observed, "{name} frame {index}");
            };
            check(last);
            assert_eq!(cached(), MIN_SHOWN, "{name}");
            check(MIN_SHOWN);
            assert_eq!(cached(), MIN_SHOWN + 1, "{name}");
            for index in 0..actual.starts.len() {
                check(index);
            }
            assert_eq!(cached(), actual.starts.len(), "{name}");
            assert!(clip.player.lock().unwrap().is_none(), "{name}");
            for index in [last, 0, MIN_SHOWN, 1, last] {
                check(index);
            }
        }
    }

    #[test]
    fn a_cached_clip_keeps_its_opening_decoder_for_the_rest_of_the_loop() {
        let h264_file = NamedTempFile::new().unwrap();
        let mut h264_cmd = process::command();
        h264_cmd
            .args([
                "-i",
                "fixtures/long.mp4",
                "-map",
                "0:v:0",
                "-frames:v",
                "90",
                "-c:v",
                "copy",
                "-movflags",
                "faststart",
                "-f",
                "mp4",
                "-y",
            ])
            .arg(h264_file.path());
        assert!(
            process::run(
                h264_cmd,
                |output| read_bounded(output, MAX_INFO),
                |info| read_bounded(info, MAX_INFO),
            )
            .unwrap()
            .0
            .is_some()
        );
        let vp9_file = NamedTempFile::new().unwrap();
        let mut vp9_cmd = process::command();
        vp9_cmd
            .args([
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=96x64:rate=30:alpha=160",
                "-frames:v",
                "40",
                "-c:v",
                "libvpx-vp9",
                "-pix_fmt",
                "yuva420p",
                "-f",
                "webm",
                "-y",
            ])
            .arg(vp9_file.path());
        let built = process::run(
            vp9_cmd,
            |output| read_bounded(output, MAX_INFO),
            |info| read_bounded(info, MAX_INFO),
        )
        .unwrap();
        assert!(built.0.is_some());
        let h264 = std::fs::read(h264_file.path()).unwrap();
        let vp9 = std::fs::read(vp9_file.path()).unwrap();
        let hevc = std::fs::read("fixtures/hevc-long.mp4").unwrap();
        let av1 = std::fs::read("fixtures/av1-long.mp4").unwrap();
        for (label, data, demuxer, decoder) in [
            ("h264", h264.clone(), "mov", "h264"),
            ("hevc", hevc, "mov", "hevc"),
            ("av1", av1, "mov", "libdav1d"),
            ("vp9", vp9, "matroska", "libvpx-vp9"),
        ] {
            let baseline = Input::new(&data, demuxer, decoder)
                .unwrap()
                .open_whole()
                .unwrap();
            let actual = Input::new(&data, demuxer, decoder).unwrap().open().unwrap();
            let Source::Clip(clip) = &actual.source else {
                panic!("expected lazy clip for {label}");
            };
            let opening_id = {
                let mut guard = clip.player.lock().unwrap();
                let player = guard.as_mut().expect(label);
                assert_eq!(player.next, MIN_SHOWN, "{label}");
                player.frames.id()
            };
            let mut expected = vec![0; baseline.size.bytes];
            let mut observed = vec![0; actual.size.bytes];
            for index in 0..actual.starts.len() {
                let at = actual.starts[index] as f64 / SECOND as f64;
                baseline.render(at, &mut expected).unwrap();
                actual.render(at, &mut observed).unwrap();
                assert!(observed == expected, "{label} frame {index}");
                if index + 1 < actual.starts.len() {
                    let mut guard = clip.player.lock().unwrap();
                    let player = guard.as_mut().expect(label);
                    assert_eq!(player.frames.id(), opening_id, "{label} frame {index}");
                }
            }
            assert!(clip.player.lock().unwrap().is_none(), "{label}");
        }
        let idle = Input::new(&h264, "mov", "h264").unwrap().open().unwrap();
        if let Source::Clip(clip) = &idle.source {
            clip.player.lock().unwrap().as_mut().unwrap().used -= IDLE * 2;
        }
        let _other = Input::new(&h264, "mov", "h264").unwrap().open().unwrap();
        let Source::Clip(idle_clip) = &idle.source else {
            unreachable!()
        };
        assert!(idle_clip.player.lock().unwrap().is_none());
        let mut frame = vec![0; idle.size.bytes];
        idle.render(idle.starts[MIN_SHOWN] as f64 / SECOND as f64, &mut frame)
            .unwrap();
    }

    #[test]
    fn a_taken_frame_is_the_rendered_one_and_can_be_shown_again() {
        let open = || Media::open(include_bytes!("../fixtures/long.mp4")).unwrap();
        let (taken, rendered) = (open(), open());
        let mut out = vec![0; rendered.size.bytes];
        for index in [0, 1, 2, 2, 40, 41, 300, 299, 659, 659, 0] {
            let seconds = rendered.starts[index] as f64 / SECOND as f64;
            rendered.render(seconds, &mut out).unwrap();
            let (_, _, pixels) = taken.take(seconds, 8).unwrap();
            assert!(pixels == out, "{index}");
            assert_eq!(pixels.capacity(), out.len());
            let Source::Clip(clip) = &taken.source else {
                unreachable!()
            };
            assert!(
                clip.player
                    .lock()
                    .unwrap()
                    .as_ref()
                    .unwrap()
                    .pixels
                    .is_empty()
            );
            if index % 2 == 0 {
                taken.render(seconds, &mut out).unwrap();
                assert!(pixels == out, "{index}");
            }
        }
        assert!(taken.take(f64::NAN, u32::MAX).is_none());
    }

    #[test]
    fn seeking_a_clip_with_one_tick_per_frame_skips_the_previous_frame() {
        let file = NamedTempFile::new().unwrap();
        let mut command = process::command();
        command
            .args(["-i", "fixtures/long.mp4", "-c", "copy"])
            .args(["-video_track_timescale", "30", "-f", "mp4", "-y"])
            .arg(file.path());
        process::run(
            command,
            |output| read_bounded(output, MAX_INFO),
            |info| read_bounded(info, MAX_INFO),
        )
        .unwrap();
        let clip = Media::open(&std::fs::read(file.path()).unwrap()).unwrap();
        let original = Media::open(include_bytes!("../fixtures/long.mp4")).unwrap();
        assert_eq!(clip.starts, original.starts);
        let (mut expected, mut out) = (vec![0; clip.size.bytes], vec![0; clip.size.bytes]);
        for index in [61, 62, 659, 1, 0] {
            let seconds = clip.starts[index] as f64 / SECOND as f64;
            original.render(seconds, &mut expected).unwrap();
            clip.render(seconds, &mut out).unwrap();
            assert!(out == expected, "frame {index}");
        }
    }

    #[test]
    fn a_fragmented_clip_starts_before_a_key_frame_at_the_asked_frame() {
        let mut command = process::command();
        command
            .args(["-i", "fixtures/long.mp4", "-c", "copy"])
            .args([
                "-movflags",
                "frag_keyframe+empty_moov",
                "-f",
                "mp4",
                "pipe:1",
            ]);
        let (data, _) = process::run(
            command,
            |output| read_bounded(output, MAX_OUTPUT),
            |info| read_bounded(info, MAX_INFO),
        )
        .unwrap();
        let whole = Media::open(include_bytes!("../fixtures/long.mp4")).unwrap();
        let fragmented = Media::open(&data.unwrap()).unwrap();
        assert_eq!(fragmented.starts, whole.starts);
        assert_eq!(
            [&whole, &fragmented].map(
                |media| matches!(&media.source, Source::Clip(clip) if clip.input.is_fragmented)
            ),
            [false, true]
        );
        let (mut expected, mut out) = (vec![0; whole.size.bytes], vec![0; whole.size.bytes]);
        for index in [359, 119, 239, 118, 480, 121, 658] {
            let seconds = whole.starts[index] as f64 / SECOND as f64;
            whole.render(seconds, &mut expected).unwrap();
            fragmented.render(seconds, &mut out).unwrap();
            assert!(out == expected, "{index}");
        }
    }

    #[test]
    fn fragments_are_found_only_as_whole_boxes() {
        let sized =
            |size: u32, kind: &[u8], body: &[u8]| [&size.to_be_bytes()[..], kind, body].concat();
        let moof = sized(8, b"moof", b"");
        let long = sized(1, b"free", &[&20u64.to_be_bytes()[..], b"moof"].concat());
        assert!(has_fragments(
            &[sized(12, b"ftyp", b"isom"), moof.clone()].concat()
        ));
        assert!(has_fragments(&[long.clone(), moof.clone()].concat()));
        assert!(!has_fragments(&long));
        assert!(!has_fragments(&sized(16, b"mdat", &moof)));
        for size in [0, 7, u32::MAX] {
            assert!(!has_fragments(
                &[sized(size, b"free", b""), moof.clone()].concat()
            ));
        }
        assert!(!has_fragments(b""));
    }

    #[test]
    fn opening_a_streamed_clip_checks_its_times_without_packing_frames() {
        let input = Input::new(include_bytes!("../fixtures/long.mp4"), "mov", "h264").unwrap();
        let (actual, frames, _) = input.preview().unwrap();
        let expected = decoded_timeline(&input).unwrap();
        assert_eq!(actual.starts, expected.starts);
        assert_eq!(actual.duration, expected.duration);
        assert_eq!(frames.len(), 0);
    }

    #[test]
    fn a_clip_over_the_frame_limit_opens_with_its_whole_timeline() {
        let media = Media::open(include_bytes!("../fixtures/long.mp4")).unwrap();
        assert!(matches!(media.source, Source::Clip(_)));
        assert_eq!((media.starts.len(), media.duration), (660, 22 * SECOND));
    }

    #[test]
    fn an_idle_clip_gives_up_its_decoder_and_plays_on() {
        let data = include_bytes!("../fixtures/long.mp4");
        let open = || streamed(Input::new(data, "mov", "h264").unwrap()).unwrap();
        let playing = |media: &Media| matches!(&media.source, Source::Clip(clip) if clip.player.lock().unwrap().is_some());
        let (first, second, third) = (open(), open(), open());
        let (mut before, mut after) = (vec![0; first.size.bytes], vec![0; first.size.bytes]);
        first.render(9., &mut before).unwrap();
        second.render(0., &mut after).unwrap();
        assert!(playing(&first) && playing(&second));
        if let Source::Clip(clip) = &first.source {
            clip.player.lock().unwrap().as_mut().unwrap().used -= IDLE * 2;
        }
        third.render(0., &mut after).unwrap();
        assert!(!playing(&first) && playing(&second) && playing(&third));
        first.render(9., &mut after).unwrap();
        assert!(before == after);
    }

    #[test]
    fn packet_times_fast_scaler_and_edge_fields_match_reference() {
        let timebases = [
            (0u32, 0u32),
            (1, 0),
            (0, 7),
            (1, 1000),
            (1, 15360),
            (1001, 30000),
            (1, 29997),
            (1, 90000),
            (1, 1_000_000),
            (7, 3),
            (u32::MAX, 2),
            (u32::MAX, u32::MAX),
        ];
        let values = [
            i64::MIN,
            i64::MIN + 1,
            -999_999,
            -3,
            -1,
            0,
            1,
            3,
            999_999,
            i64::MAX - 1,
            i64::MAX,
        ];
        for (seconds, ticks) in timebases {
            let scaler = Scaler::new(seconds, ticks);
            let scale = i128::from(seconds) * i128::from(SECOND);
            let denom = i128::from(ticks);
            for time in values {
                let expected = (|| {
                    let scaled = i128::from(time) * scale;
                    let half = denom / 2 * scaled.signum();
                    i64::try_from((scaled + half).checked_div(denom)?).ok()
                })();
                assert_eq!(scaler.micros(time), expected, "{seconds}/{ticks} at {time}");
            }
        }
        assert_eq!(packet_times("#tb 0: 1/0\n").unwrap().times.len(), 0);
        assert_eq!(
            packet_times("#tb 0: 1/0\n0, 0, 0, 1, 4, 0, F=0x0004\n")
                .unwrap()
                .times
                .len(),
            0
        );
        assert!(packet_times("#tb 0: 1/0\n0, 0, 0, 1, 4, 0\n").is_none());
        let parsed =
            packet_times("#tb 0: 1/1000\n\t0, \t-5, +10, 20, 4, 0, \tF=0x0001\t\n").unwrap();
        assert_eq!(parsed.times, [(10_000, 20_000)]);
        assert_eq!(parsed.preroll, [-5_000..10_000]);
        let plus_flag = packet_times("#tb 0: 1/1000\n0, 0, 1, 2, 4, 0, F=0x+1\n").unwrap();
        assert_eq!(plus_flag.times, [(1_000, 2_000)]);
        let nbsp = packet_times("#tb 0: 1/1000\n0, \u{00a0}5, 10, 20, 4, 0\n").unwrap();
        assert_eq!(nbsp.times, [(10_000, 20_000)]);
        assert_eq!(nbsp.preroll, [5_000..10_000]);
    }
}
