use super::audio::lock;
use loom_win32_shell::speech::{Feed, HYPOTHESIS, RECOGNITION, REJECTION, locale, recognize};
use safer_ffi::prelude::*;
use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    sync::{
        Arc, LazyLock, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering::SeqCst},
    },
    thread,
};
use windows::core::{HRESULT, Result};
use windows_registry::LOCAL_MACHINE;

const ENGINES: &str = r"SOFTWARE\Microsoft\Speech\Recognizers\Tokens";

type Engine = (String, Vec<(String, String)>);

#[derive_ReprC]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoomSpeechEvent {
    Partial,
    Phrase,
    Stopped,
    Failed,
}

struct Task {
    locale: String,
    rate: Option<u32>,
    feed: Arc<Feed>,
    started: AtomicBool,
    finished: AtomicBool,
}

static TASKS: LazyLock<Mutex<HashMap<u32, Arc<Task>>>> = LazyLock::new(Mutex::default);
static LAST: AtomicU32 = AtomicU32::new(0);

fn task(id: u32) -> Option<Arc<Task>> {
    lock(&TASKS).get(&id).cloned()
}

fn engines() -> Result<Vec<Engine>> {
    let engines = LOCAL_MACHINE.open(ENGINES)?;
    let read = |name: String| {
        let key = engines.open(format!(r"{name}\Attributes")).ok()?;
        let attributes = key.values().into_iter().flatten().filter_map(|(name, value)| Some((name, String::try_from(value).ok()?))).collect();
        Some((format!(r"HKEY_LOCAL_MACHINE\{ENGINES}\{name}"), attributes))
    };
    Ok(engines.keys()?.filter_map(read).collect())
}

fn languages(attributes: &[(String, String)]) -> Vec<u32> {
    let find = |wanted: &str| attributes.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, value)| value.as_str());
    if find("Dictation").is_none() {
        return Vec::new();
    }
    let codes = find("Language").unwrap_or_default().split(';').filter_map(|code| u32::from_str_radix(code.trim(), 16).ok());
    let all: Vec<_> = codes.filter(|code| *code != 0).collect();
    let regional: Vec<_> = all.iter().copied().filter(|code| code >> 10 & 0x3f != 0).collect();
    if regional.is_empty() { all } else { regional }
}

fn key(locale: &str) -> String {
    locale.replace('_', "-").to_lowercase()
}

fn dictation(engines: Vec<Engine>) -> Vec<(String, String)> {
    let mut known = HashSet::new();
    let mut offered = Vec::new();
    for (engine, attributes) in engines {
        for locale in languages(&attributes).into_iter().filter_map(locale) {
            if known.insert(key(&locale)) {
                offered.push((locale, engine.clone()));
            }
        }
    }
    offered
}

fn chosen(engines: Vec<Engine>, locale: &str) -> Option<String> {
    let wanted = key(locale);
    dictation(engines).into_iter().find(|(locale, _)| key(locale) == wanted).map(|(_, engine)| engine)
}

fn pcm(sample: f32) -> i16 {
    (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16
}

fn phrases(send: impl Fn(LoomSpeechEvent, &str)) -> impl Fn(i32, &str) {
    let shown = Cell::new(false);
    move |kind, words| match kind {
        HYPOTHESIS => {
            shown.set(true);
            send(LoomSpeechEvent::Partial, words);
        }
        RECOGNITION => {
            shown.set(false);
            send(LoomSpeechEvent::Phrase, words);
        }
        REJECTION if shown.replace(false) => send(LoomSpeechEvent::Partial, ""),
        _ => {}
    }
}

fn ending(ended: Result<Option<HRESULT>>, finished: bool) -> Option<LoomSpeechEvent> {
    let status = ended.unwrap_or_else(|error| Some(error.code()))?;
    Some(if status.is_ok() && finished { LoomSpeechEvent::Stopped } else { LoomSpeechEvent::Failed })
}

impl Task {
    fn new(locale: &str, rate: f64) -> Self {
        Self {
            locale: locale.to_owned(),
            rate: (8_000.0..=192_000.0).contains(&rate).then(|| rate.round() as u32),
            feed: Arc::default(),
            started: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        }
    }

    fn finish(&self) {
        self.finished.store(true, SeqCst);
        self.feed.finish();
    }

    fn listen(&self, engine: Option<String>, send: impl Fn(LoomSpeechEvent, &str)) {
        let ended = match (engine, self.rate) {
            (Some(engine), Some(rate)) => {
                let ended = recognize(&engine, &self.feed, rate, phrases(&send));
                ending(ended, self.finished.load(SeqCst))
            }
            _ => Some(LoomSpeechEvent::Failed),
        };
        self.feed.close();
        if let Some(ended) = ended {
            send(ended, "");
        }
    }
}

#[ffi_export]
pub fn loom_speech_locales(found: extern "C" fn(char_p::Raw)) {
    let locales: Vec<_> = dictation(engines().unwrap_or_default()).into_iter().map(|(locale, _)| locale).collect();
    if let Ok(locales) = char_p::Box::try_from(locales.join("\n")) {
        found(locales.as_ref().into());
    }
}

#[ffi_export]
pub fn loom_speech_supports(locale: char_p::Ref<'_>) -> bool {
    chosen(engines().unwrap_or_default(), locale.to_str()).is_some()
}

#[ffi_export]
pub fn loom_speech_open(locale: char_p::Ref<'_>, rate: f64) -> u32 {
    let id = LAST.fetch_add(1, SeqCst) + 1;
    lock(&TASKS).insert(id, Arc::new(Task::new(locale.to_str(), rate)));
    id
}

#[ffi_export]
pub fn loom_speech_start(id: u32, reply: u32, event: extern "C" fn(u32, LoomSpeechEvent, char_p::Raw)) -> bool {
    let Some(task) = task(id).filter(|task| !task.started.swap(true, SeqCst)) else { return false };
    let send = move |kind, words: &str| {
        if let Ok(words) = char_p::Box::try_from(words.to_owned()) {
            event(reply, kind, words.as_ref().into());
        }
    };
    let listen = move || task.listen(chosen(engines().unwrap_or_default(), &task.locale), send);
    if thread::Builder::new().name("loom-speech".into()).spawn(listen).is_err() {
        send(LoomSpeechEvent::Failed, "");
    }
    true
}

#[ffi_export]
pub fn loom_speech_write(id: u32, samples: c_slice::Ref<'_, f32>) {
    if let Some(task) = task(id) {
        task.feed.write(&samples.iter().copied().map(pcm).collect::<Vec<_>>());
    }
}

#[ffi_export]
pub fn loom_speech_finish(id: u32) {
    if let Some(task) = task(id) {
        task.finish();
    }
}

#[ffi_export]
pub fn loom_speech_close(id: u32) {
    let closed = lock(&TASKS).remove(&id);
    if let Some(task) = closed {
        task.feed.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        cell::RefCell,
        iter::repeat_n,
        sync::mpsc::{Receiver, channel},
        thread::JoinHandle,
        time::{Duration, Instant},
    };
    use windows::{Media::SpeechSynthesis::SpeechSynthesizer, Storage::Streams::DataReader, core::h};

    const LONGEST: Duration = Duration::from_secs(60);
    static VOICE: LazyLock<(u32, Vec<i16>)> = LazyLock::new(|| voice().unwrap());

    fn open(engine: String, rate: u32) -> (Arc<Task>, JoinHandle<()>, Receiver<(LoomSpeechEvent, String)>) {
        let (task, (send, receive)) = (Arc::new(Task::new("", rate.into())), channel());
        let listened = task.clone();
        let thread = thread::spawn(move || listened.listen(Some(engine), |kind, words| send.send((kind, words.to_owned())).unwrap()));
        (task, thread, receive)
    }

    fn engine(token: &str, attributes: &[(&str, &str)]) -> Engine {
        (token.to_owned(), attributes.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect())
    }

    fn told(events: &[(i32, &str)]) -> Vec<(LoomSpeechEvent, String)> {
        let told = RefCell::new(Vec::new());
        let heard = phrases(|kind, words| told.borrow_mut().push((kind, words.to_owned())));
        events.iter().for_each(|(kind, words)| heard(*kind, words));
        drop(heard);
        told.into_inner()
    }

    fn voice() -> Result<(u32, Vec<i16>)> {
        let stream = SpeechSynthesizer::new()?.SynthesizeTextToStreamAsync(h!("good morning, how are you today"))?.join()?;
        let reader = DataReader::CreateDataReader(&stream)?;
        let mut wave = vec![0; reader.LoadAsync(stream.Size()? as u32)?.join()? as usize];
        reader.ReadBytes(&mut wave)?;
        let start = wave.windows(4).position(|name| name == b"data").unwrap() + 8;
        let samples = wave[start..].chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]])).collect();
        Ok((u32::from_le_bytes(wave[24..28].try_into().unwrap()), samples))
    }

    #[test]
    fn audio_is_read_in_whole_pieces_until_it_ends() {
        let (feed, (send, pieces)) = (Arc::new(Feed::default()), channel());
        let reader = feed.clone();
        feed.write(&[1, -2]);
        thread::spawn(move || {
            let mut piece = [0; 6];
            while let count @ 1.. = reader.read(&mut piece) {
                send.send(piece[..count].to_vec()).unwrap();
            }
        });
        feed.write(&[3, 4]);
        assert_eq!(pieces.recv_timeout(LONGEST), Ok(vec![1, 0, 254, 255, 3, 0]));
        feed.finish();
        feed.write(&[5]);
        assert_eq!(pieces.iter().collect::<Vec<_>>(), [vec![4, 0]]);
    }

    #[test]
    fn closing_or_too_much_audio_ends_a_waiting_read() {
        let ends: [fn(&Feed); 2] = [Feed::close, |feed| feed.write(&vec![0; 40 << 20])];
        for end in ends {
            let feed = Arc::new(Feed::default());
            let reader = feed.clone();
            let thread = thread::spawn(move || reader.read(&mut [0; 2]));
            end(&feed);
            feed.write(&[1]);
            assert_eq!(thread.join().unwrap(), 0);
            assert_eq!(Arc::strong_count(&feed), 1);
        }
    }

    #[test]
    fn only_dictation_engines_offer_their_languages() {
        let commands = engine("commands", &[("Language", "407"), ("CommandAndControl", ""), ("Alternates", "CC;Dictation")]);
        let installed = vec![
            commands.clone(),
            engine("english", &[("language", "409; 9;809"), ("DICTATION", "")]),
            engine("duplicate", &[("Language", "409"), ("Dictation", "")]),
            engine("generic", &[("Language", "9"), ("Dictation", "")]),
            engine("unknown", &[("Language", "fff1;0;x;"), ("Dictation", "")]),
            engine("missing", &[("Dictation", "")]),
        ];
        let offered = [("en-US", "english"), ("en-GB", "english"), ("en", "generic")];
        assert_eq!(dictation(installed), offered.map(|(locale, engine)| (locale.to_owned(), engine.to_owned())));
        assert!(dictation(vec![commands]).is_empty());
    }

    #[test]
    fn languages_have_the_names_of_windows() {
        assert_eq!([0x409, 0x804, 0x9, 0xfff1].map(|code| locale(code).unwrap_or_default()), ["en-US", "zh-CN", "en", ""]);
    }

    #[test]
    fn a_locale_opens_its_own_engine() {
        let installed = ["english", "german"].iter().zip(["409", "407"]).map(|(name, code)| engine(name, &[("Language", code), ("Dictation", "")]));
        let installed: Vec<_> = installed.collect();
        for (locale, name) in [("en-US", Some("english")), ("DE_de", Some("german")), ("en-GB", None), ("de", None), ("", None)] {
            assert_eq!(chosen(installed.clone(), locale).as_deref(), name, "{locale}");
        }
    }

    #[test]
    fn hypotheses_become_final_phrases() {
        let heard = [(HYPOTHESIS, "good"), (HYPOTHESIS, "good morning"), (RECOGNITION, "Good morning"), (35, "sound"), (HYPOTHESIS, "how")];
        let shown = [
            (LoomSpeechEvent::Partial, "good"),
            (LoomSpeechEvent::Partial, "good morning"),
            (LoomSpeechEvent::Phrase, "Good morning"),
            (LoomSpeechEvent::Partial, "how"),
        ];
        assert_eq!(told(&heard), shown.map(|(kind, words)| (kind, words.to_owned())));
    }

    #[test]
    fn a_rejected_phrase_is_removed_once() {
        let heard = [(REJECTION, ""), (HYPOTHESIS, "noise"), (REJECTION, "noise"), (REJECTION, ""), (RECOGNITION, "Yes"), (REJECTION, "")];
        let shown = [(LoomSpeechEvent::Partial, "noise"), (LoomSpeechEvent::Partial, ""), (LoomSpeechEvent::Phrase, "Yes")];
        assert_eq!(told(&heard), shown.map(|(kind, words)| (kind, words.to_owned())));
    }

    #[test]
    fn samples_are_converted_within_the_range_of_pcm() {
        let samples = [0.0, 0.5, -0.5, 1.0, -1.0, 2.0, -2.0, f32::INFINITY, f32::NEG_INFINITY, f32::NAN];
        assert_eq!(samples.map(pcm), [0, 16_384, -16_384, 32_767, -32_767, 32_767, -32_767, 32_767, -32_767, 0]);
    }

    #[test]
    fn audio_from_before_the_start_is_kept_and_none_follows_its_end() {
        let locale = char_p::Box::try_from("loom-missing".to_owned()).unwrap();
        let id = loom_speech_open(locale.as_ref(), 16_000.0);
        loom_speech_write(id, c_slice::Ref::from(&[1.0, -1.0][..]));
        loom_speech_write(id, c_slice::Ref::from(&[0.0][..]));
        loom_speech_finish(id);
        loom_speech_write(id, c_slice::Ref::from(&[1.0][..]));
        let task = task(id).unwrap();
        let mut heard = [9; 8];
        assert_eq!(task.feed.read(&mut heard), 6);
        assert_eq!(heard[..6], [0xff, 0x7f, 0x01, 0x80, 0, 0]);
        assert!(task.finished.load(SeqCst));
        loom_speech_close(id);
    }

    #[test]
    fn only_an_end_that_was_asked_for_is_not_a_failure() {
        let (good, bad) = (HRESULT(0), HRESULT(-2_147_201_012));
        assert_eq!(ending(Ok(Some(good)), true), Some(LoomSpeechEvent::Stopped));
        for (status, finished) in [(good, false), (bad, true), (bad, false)] {
            assert_eq!(ending(Ok(Some(status)), finished), Some(LoomSpeechEvent::Failed));
        }
        assert_eq!(ending(Err(bad.into()), true), Some(LoomSpeechEvent::Failed));
        assert_eq!(ending(Ok(None), true), None);
    }

    #[test]
    fn a_rate_that_no_microphone_has_is_a_failure() {
        for rate in [0.0, 7_999.0, 192_001.0, -1.0, f64::NAN, f64::INFINITY] {
            let (task, told) = (Task::new("", rate), RefCell::new(Vec::new()));
            task.listen(Some(String::new()), |kind, words| told.borrow_mut().push((kind, words.to_owned())));
            assert_eq!(told.into_inner(), [(LoomSpeechEvent::Failed, String::new())], "{rate}");
        }
        assert_eq!([8_000.0, 44_100.4, 192_000.0].map(|rate| Task::new("", rate).rate), [Some(8_000), Some(44_100), Some(192_000)]);
    }

    #[test]
    fn a_speech_starts_once_and_never_after_closing() {
        static ENDED: Mutex<Vec<(u32, LoomSpeechEvent)>> = Mutex::new(Vec::new());
        extern "C" fn event(id: u32, kind: LoomSpeechEvent, _: char_p::Raw) {
            lock(&ENDED).push((id, kind));
        }
        let locale = char_p::Box::try_from("loom-missing".to_owned()).unwrap();
        assert!(!loom_speech_supports(locale.as_ref()));
        let (closed, started) = (loom_speech_open(locale.as_ref(), 16_000.0), loom_speech_open(locale.as_ref(), 16_000.0));
        loom_speech_close(closed);
        assert!(!loom_speech_start(closed, 7, event));
        assert!(loom_speech_start(started, 8, event) && !loom_speech_start(started, 9, event));
        let begun = Instant::now();
        while lock(&ENDED).is_empty() && begun.elapsed() < LONGEST {
            thread::sleep(Duration::from_millis(5));
        }
        loom_speech_close(started);
        assert_eq!(*lock(&ENDED), [(8, LoomSpeechEvent::Failed)]);
        assert!(task(started).is_none());
    }

    #[test]
    fn a_missing_engine_ends_with_an_error() {
        let (task, thread, events) = open(format!(r"HKEY_LOCAL_MACHINE\{ENGINES}\loom-missing"), 16_000);
        thread.join().unwrap();
        assert_eq!(events.iter().collect::<Vec<_>>(), [(LoomSpeechEvent::Failed, String::new())]);
        assert_eq!(Arc::strong_count(&task.feed), 1);
    }

    #[test]
    #[ignore = "needs an English speech recognizer"]
    fn a_spoken_sentence_is_recognized_at_both_rates_of_the_app() {
        let (rate, samples) = &*VOICE;
        assert_eq!(*rate, 16_000);
        for times in [1, 3] {
            let (task, thread, events) = open(chosen(engines().unwrap(), "en-US").unwrap(), rate * times as u32);
            for part in samples.chunks(1_600) {
                task.feed.write(&part.iter().flat_map(|sample| repeat_n(*sample, times)).collect::<Vec<_>>());
            }
            task.feed.write(&vec![0; *rate as usize * times]);
            let mut heard = vec![events.recv_timeout(LONGEST).unwrap()];
            while heard[heard.len() - 1].0 != LoomSpeechEvent::Phrase {
                heard.push(events.recv_timeout(LONGEST).unwrap());
            }
            task.finish();
            thread.join().unwrap();
            let events: Vec<_> = heard.into_iter().chain(events).collect();
            assert!(events.iter().any(|(kind, words)| *kind == LoomSpeechEvent::Partial && words.starts_with("good")), "{events:?}");
            assert!(events.iter().any(|(kind, words)| *kind == LoomSpeechEvent::Phrase && words.to_lowercase().contains("good morning")), "{events:?}");
            assert_eq!(events.iter().filter(|(kind, _)| *kind == LoomSpeechEvent::Stopped).count(), 1);
            assert_eq!(events.last(), Some(&(LoomSpeechEvent::Stopped, String::new())));
            assert_eq!(Arc::strong_count(&task.feed), 1);
        }
    }

    #[test]
    #[ignore = "needs an English speech recognizer"]
    fn closing_releases_the_engine_at_any_time() {
        let (rate, samples) = &*VOICE;
        for delay in [0, 5, 20, 50, 100, 300, 1_000] {
            let (task, thread, events) = open(chosen(engines().unwrap(), "en-US").unwrap(), *rate);
            task.feed.write(samples);
            thread::sleep(Duration::from_millis(delay));
            let closed = Instant::now();
            task.feed.close();
            thread.join().unwrap();
            assert!(closed.elapsed() < Duration::from_secs(5), "{delay} ms: {:?}", closed.elapsed());
            assert!(events.iter().all(|(kind, _)| matches!(kind, LoomSpeechEvent::Partial | LoomSpeechEvent::Phrase)), "{delay} ms");
            assert_eq!(Arc::strong_count(&task.feed), 1);
        }
    }
}
