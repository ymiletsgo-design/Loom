use super::{
    answer::opened,
    audio::lock,
    kept_sounds::{Decoded, Kept, decoded, known},
    speaker::{Frames, Speaker},
};
use safer_ffi::prelude::*;
use std::{
    collections::HashMap,
    env,
    fs::File,
    io::Read,
    path::PathBuf,
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{Receiver, Sender, channel},
    },
    thread,
};
use windows::{
    Foundation::TypedEventHandler,
    Media::{
        Core::MediaSource,
        Playback::{MediaPlayer, MediaPlayerAudioCategory},
    },
    Storage::Streams::{DataWriter, InMemoryRandomAccessStream},
    core::{Error, HSTRING, Result},
};
use winsafe::{MessageBeep, co};

const RATES: std::ops::RangeInclusive<u32> = 8_000..=192_000;
const MOST_FILE_BYTES: u64 = 16 << 20;

enum Step {
    Play(Vec<u8>, f32),
    Volume(f32),
    Stop,
}

static LAST: AtomicU32 = AtomicU32::new(0);
static KEPT: Mutex<Kept<Decoded>> = Mutex::new(Kept::new());
static DECODING: Mutex<()> = Mutex::new(());
static SPEAKER: LazyLock<Arc<Speaker>> = LazyLock::new(Speaker::new);
static STEPS: LazyLock<Option<Sender<(u32, Step)>>> = LazyLock::new(|| {
    let (send, receive) = channel();
    let ended = send.clone();
    thread::Builder::new().name("loom-sounds".into()).spawn(move || run(receive, &ended)).ok()?;
    Some(send)
});

pub(super) fn stream(bytes: &[u8]) -> Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}

fn player() -> Result<MediaPlayer> {
    let made = thread::Builder::new().name("loom-player".into()).spawn(|| {
        let player = MediaPlayer::new()?;
        player.CommandManager()?.SetIsEnabled(false)?;
        Ok(player)
    })?;
    made.join().unwrap_or_else(|_| Err(Error::empty()))
}

fn play(bytes: &[u8], volume: f32, ended: impl Fn(bool) + Clone + Send + 'static) -> Result<MediaPlayer> {
    let stream = stream(bytes)?;
    let player = player()?;
    player.SetAudioCategory(MediaPlayerAudioCategory::SoundEffects)?;
    player.SetVolume(volume.into())?;
    let failed = ended.clone();
    player.MediaEnded(&TypedEventHandler::new(move |_, _| {
        ended(true);
        Ok(())
    }))?;
    player.MediaFailed(&TypedEventHandler::new(move |_, _| {
        failed(false);
        Ok(())
    }))?;
    player.SetSource(&MediaSource::CreateFromStream(&stream, &HSTRING::new())?)?;
    player.Play()?;
    Ok(player)
}

fn run(steps: Receiver<(u32, Step)>, ended: &Sender<(u32, Step)>) {
    let mut players = HashMap::new();
    for (id, step) in steps {
        match step {
            Step::Play(bytes, volume) => {
                let ended = ended.clone();
                if let Ok(player) = play(&bytes, volume, move |_| _ = ended.send((id, Step::Stop))) {
                    players.insert(id, player);
                }
            }
            Step::Volume(volume) => _ = players.get(&id).map(|player: &MediaPlayer| player.SetVolume(volume.into())),
            Step::Stop => _ = players.remove(&id).map(|player| player.Close()),
        }
    }
}

fn send(id: u32, step: Step) {
    if let Some(Some(steps)) = LazyLock::get(&STEPS) {
        let _ = steps.send((id, step));
    }
}

fn frames(samples: &[f32], channels: usize) -> Option<Frames> {
    let (left, right) = match channels {
        1 => (samples, samples),
        2 if samples.len().is_multiple_of(2) => samples.split_at(samples.len() / 2),
        _ => return None,
    };
    (!left.is_empty()).then(|| left.iter().zip(right).map(|(left, right)| [*left, *right]).collect())
}

fn file(name: &str, place: &str) -> Option<PathBuf> {
    if name.contains(['\\', '/', ':']) {
        return None;
    }
    let name = match name {
        "" => return Some(place.into()),
        "Glass" => "Windows Notify System Generic",
        name => name,
    };
    let folder = match place {
        "" => PathBuf::from(env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into())).join("Media"),
        folder => folder.into(),
    };
    Some(folder.join(format!("{name}.wav")))
}

fn read(file: PathBuf) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(file).ok()?.take(MOST_FILE_BYTES + 1).read_to_end(&mut bytes).ok()?;
    (1..=MOST_FILE_BYTES).contains(&(bytes.len() as u64)).then_some(bytes)
}

#[ffi_export]
pub fn loom_sound_open(name: char_p::Ref<'_>, place: char_p::Ref<'_>) -> usize {
    opened(file(name.to_str(), place.to_str()).and_then(read).unwrap_or_default())
}

#[ffi_export]
pub fn loom_sound_audible() -> bool {
    loom_win32_shell::audible().unwrap_or(false)
}

#[ffi_export]
pub fn loom_sound_beep() {
    let _ = MessageBeep(co::MBP::OK);
}

fn begin(id: u32, bytes: Vec<u8>, sound: Decoded, repeats: i32) {
    if let Some(sound) = sound.sound {
        match (frames(&sound.samples, sound.channels as usize), u32::try_from(sound.rate)) {
            (Some(frames), Ok(rate)) if RATES.contains(&rate) => SPEAKER.start(id, frames, rate, repeats),
            _ => _ = SPEAKER.stop(id),
        }
    } else if repeats != 0 {
        SPEAKER.stop(id);
    } else {
        SPEAKER.hand_over(id, |volume| {
            LazyLock::force(&STEPS);
            send(id, Step::Play(bytes, volume));
        });
    }
}

#[ffi_export]
pub fn loom_sound_start(bytes: c_slice::Ref<'_, u8>, volume: f32, repeats: i32) -> u32 {
    let id = LAST.fetch_add(1, Ordering::Relaxed).wrapping_add(1).max(1);
    if bytes.is_empty() || !SPEAKER.reserve(id, volume) {
        return 0;
    }
    let (bytes, repeating) = (bytes.to_vec(), repeats != 0);
    if let Some(sound) = known(&bytes, repeating, &KEPT) {
        begin(id, bytes, sound, repeats);
        return id;
    }
    let started = thread::Builder::new().name("loom-sound".into()).spawn(move || {
        let decoding = lock(&DECODING);
        if SPEAKER.holds(id) {
            let sound = decoded(&bytes, repeating, &KEPT);
            drop(decoding);
            begin(id, bytes, sound, repeats);
        }
    });
    if started.is_err() {
        SPEAKER.stop(id);
        return 0;
    }
    id
}

pub(super) fn play_once(bytes: &[u8]) {
    let _ = loom_sound_start(bytes.into(), 1., 0);
}

#[ffi_export]
pub fn loom_sound_volume(id: u32, volume: f32) {
    if !SPEAKER.change(id, volume) {
        send(id, Step::Volume(volume));
    }
}

#[ffi_export]
pub fn loom_sound_stop(id: u32) {
    if !SPEAKER.stop(id) {
        send(id, Step::Stop);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::answer::loom_file_picture_read;
    use std::{ffi::CString, fs, path::Path, time::Duration};
    use winsafe::{EnumThreadWindows, GetCurrentThreadId};

    fn silence(samples: u32) -> Vec<u8> {
        let size = samples * 2;
        let mut wave = b"RIFF".to_vec();
        wave.extend((36 + size).to_le_bytes());
        wave.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wave.extend(24_000u32.to_le_bytes());
        wave.extend(48_000u32.to_le_bytes());
        wave.extend(b"\x02\0\x10\0data");
        wave.extend(size.to_le_bytes());
        wave.resize(wave.len() + size as usize, 0);
        wave
    }

    fn media(name: &str) -> PathBuf {
        let folder = env::temp_dir().join(format!("loom-media-{name}-{}", std::process::id()));
        fs::create_dir_all(folder.join("Media")).unwrap();
        folder
    }

    fn sound(name: &str, folder: &Path) -> Option<Vec<u8>> {
        let (name, folder) = (CString::new(name).unwrap(), CString::new(folder.to_str().unwrap()).unwrap());
        let mut file = vec![0; loom_sound_open(name.as_c_str().into(), folder.as_c_str().into())];
        loom_file_picture_read(file.as_mut_slice().into()).then_some(file)
    }

    #[test]
    fn names_stay_in_the_media_folder() {
        let root = media("names");
        let media = root.join("Media");
        for file in ["Media/Ding.wav", "Media/Windows Notify System Generic.wav", "Outside.wav"] {
            fs::write(root.join(file), file).unwrap();
        }
        assert_eq!(sound("Ding", &media).unwrap(), b"Media/Ding.wav");
        assert_eq!(sound("Glass", &media).unwrap(), b"Media/Windows Notify System Generic.wav");
        let drive = format!("{}Ding", &media.to_str().unwrap()[..2]);
        for name in ["Missing", "../Outside", "..\\Outside", "Media/Ding", drive.as_str()] {
            assert_eq!(sound(name, &media), None, "{name}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_missing_empty_or_large_file_makes_no_sound() {
        let root = media("sizes");
        let media = root.join("Media");
        fs::write(media.join("Empty.wav"), "").unwrap();
        fs::create_dir(media.join("Folder.wav")).unwrap();
        for (name, size) in [("Most", MOST_FILE_BYTES), ("More", MOST_FILE_BYTES + 1)] {
            File::create(media.join(format!("{name}.wav"))).unwrap().set_len(size).unwrap();
        }
        assert_eq!(sound("Most", &media).map(|file| file.len() as u64), Some(MOST_FILE_BYTES));
        for name in ["Missing", "Empty", "Folder", "More"] {
            assert_eq!(sound(name, &media), None, "{name}");
            assert_eq!(sound("", &media.join(format!("{name}.wav"))), None, "{name}");
        }
        fs::write(media.join("Звук.wav"), "Ding").unwrap();
        assert_eq!(sound("", &media.join("Звук.wav")).unwrap(), b"Ding");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn without_a_folder_a_name_is_a_sound_of_windows() {
        assert!(sound("Glass", Path::new("")).is_some_and(|file| file.starts_with(b"RIFF")));
    }

    #[test]
    fn planes_of_samples_become_frames() {
        assert_eq!(frames(&[0.1, 0.2], 1).unwrap(), [[0.1; 2], [0.2; 2]]);
        assert_eq!(frames(&[0.1, 0.2, 0.3, 0.4], 2).unwrap(), [[0.1, 0.3], [0.2, 0.4]]);
        for (samples, channels) in [(&[][..], 1), (&[], 2), (&[0.1; 3], 2), (&[0.1; 6], 6), (&[0.1], 0)] {
            assert!(frames(samples, channels).is_none());
        }
    }

    fn held_until(id: u32, done: impl Fn() -> bool) -> bool {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !done() && std::time::Instant::now() < end {
            thread::sleep(Duration::from_millis(5));
        }
        SPEAKER.holds(id)
    }

    #[test]
    fn a_file_that_is_not_decoded_here_goes_to_windows_unless_it_repeats() {
        assert_eq!(loom_sound_start([].as_slice().into(), 0., 0), 0);
        let id = loom_sound_start(b"not a sound"[..].into(), 0., -1);
        assert_ne!(id, 0);
        assert!(!held_until(id, || !SPEAKER.holds(id)));
        assert!(LazyLock::get(&STEPS).is_none());
        let id = loom_sound_start(b"not a sound"[..].into(), 0., 0);
        assert!(!held_until(id, || LazyLock::get(&STEPS).is_some()));
        loom_sound_stop(id);
    }

    #[test]
    fn a_sound_stopped_before_its_turn_is_not_decoded() {
        let decoding = lock(&DECODING);
        let [stopped, played] = [b"stopped", b"played!"].map(|file| (file, loom_sound_start(file[..].into(), 0., -1)));
        loom_sound_stop(stopped.1);
        drop(decoding);
        assert!(!held_until(played.1, || !SPEAKER.holds(played.1)));
        assert_eq!([stopped.0, played.0].map(|file| known(file, true, &KEPT).is_some()), [false, true]);
    }

    #[test]
    #[ignore = "needs an audio device"]
    fn a_long_file_goes_to_windows_and_a_short_one_does_not() {
        for (seconds, here) in [(5, true), (11, false)] {
            let id = loom_sound_start(silence(24_000 * seconds)[..].into(), 0., 0);
            thread::sleep(Duration::from_millis(500));
            assert_eq!(SPEAKER.holds(id), here);
            loom_sound_stop(id);
            assert!(!SPEAKER.holds(id));
        }
    }

    #[test]
    fn a_player_leaves_no_window_on_its_thread() {
        let _player = play(&silence(2_400), 0., |_| {});
        let mut windows = 0;
        let _ = EnumThreadWindows(GetCurrentThreadId(), |_| {
            windows += 1;
            true
        });
        assert_eq!(windows, 0);
    }

    #[test]
    #[ignore = "needs an audio device"]
    fn a_device_that_is_on_is_audible() {
        assert!(loom_sound_audible());
    }

    #[test]
    #[ignore = "needs an audio device"]
    fn a_sound_ends_and_broken_data_fails() {
        let (send, receive) = channel();
        let ended = move |played| _ = send.send(played);
        let sound = play(&silence(2_400), 0., ended.clone());
        assert_eq!(receive.recv_timeout(Duration::from_secs(10)), Ok(true));
        let broken = play(b"not a sound", 0., ended);
        assert_eq!(receive.recv_timeout(Duration::from_secs(10)), Ok(false));
        assert!(broken.is_ok());
        assert_eq!(sound.unwrap().Volume().unwrap(), 0.);
    }

    #[test]
    #[ignore = "needs an audio device"]
    fn the_worker_plays_a_sound_and_hears_its_end() {
        let (steps, receive) = channel();
        let (ended, finished) = channel();
        thread::spawn(move || run(receive, &ended));
        steps.send((1, Step::Play(silence(240_000), 0.))).unwrap();
        steps.send((2, Step::Play(silence(2_400), 0.))).unwrap();
        steps.send((1, Step::Stop)).unwrap();
        assert!(matches!(finished.recv_timeout(Duration::from_secs(5)), Ok((2, Step::Stop))));
        assert!(finished.recv_timeout(Duration::from_secs(12)).is_err());
    }
}
