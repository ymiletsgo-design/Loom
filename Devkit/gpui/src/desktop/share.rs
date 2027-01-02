use super::{
    clipboard::file_path,
    page_json::{Json, Parts},
};
use icu_segmenter::GraphemeClusterSegmenter;
use safer_ffi::prelude::*;
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread,
};
use windows::{
    ApplicationModel::DataTransfer::{DataPackage, DataRequest, DataRequestedEventArgs, DataTransferManager},
    Foundation::{TypedEventHandler, Uri},
    Storage::{IStorageItem, StorageFile},
    core::{HSTRING, Interface, Ref, Result},
};
use windows_collections::IIterable;
use winsafe::HWND;

type Reply = extern "C" fn(u32, bool);

struct Content {
    title: String,
    text: String,
    link: String,
    files: Vec<String>,
}

impl Content {
    fn read(items: &str) -> Option<Self> {
        let (mut texts, mut link, mut files) = (Vec::new(), String::new(), Vec::new());
        for item in Parts::read(items)?.get("items")?.items()? {
            let [kind, value]: [String; 2] = item.items()?.iter().map(Json::text).collect::<Option<Vec<_>>>()?.try_into().ok()?;
            match kind.as_str() {
                "file" => files.extend(file_path(value.as_bytes())),
                "uri" if link.is_empty() && value.get(..4).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http")) => link = value,
                _ => texts.push(value),
            }
        }
        Self::new(&texts.join("\n"), &link, files)
    }

    fn new(text: &str, link: &str, files: Vec<String>) -> Option<Self> {
        let title = files.first().and_then(|path| path.rsplit('\\').find(|part| !part.is_empty()))
            .or_else(|| {
                text.split(['\n', '\r', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']).find(|line| {
                    GraphemeClusterSegmenter::new().segment_str(line)
                        .filter_map(|start| line[start..].chars().next())
                        .any(|first| !first.is_whitespace())
                })
            })
            .unwrap_or(link);
        if title.is_empty() {
            return None;
        }
        Some(Self { title: title.to_owned(), text: text.to_owned(), link: link.to_owned(), files })
    }
}

struct Share {
    manager: DataTransferManager,
    handler: i64,
    asked: Arc<AtomicBool>,
    id: u32,
    reply: Reply,
}

thread_local! {
    static LAST: RefCell<Option<Share>> = const { RefCell::new(None) };
}

fn item(path: &String) -> Result<Option<IStorageItem>> {
    StorageFile::GetFileFromPathAsync(&HSTRING::from(path))?.join()?.cast().map(Some)
}

fn fill(data: &DataPackage, content: &Content) -> Result<()> {
    data.Properties()?.SetTitle(&HSTRING::from(&content.title))?;
    if !content.text.is_empty() {
        data.SetText(&HSTRING::from(&content.text))?;
    }
    if !content.link.is_empty() {
        data.SetWebLink(&Uri::CreateUri(&HSTRING::from(&content.link))?)?;
    }
    if !content.files.is_empty() {
        let items = content.files.iter().map(item).collect::<Result<Vec<_>>>()?;
        data.SetStorageItemsReadOnly(&IIterable::from(items))?;
    }
    Ok(())
}

fn answer(request: &DataRequest, content: &Content, id: u32, reply: Reply) -> Result<()> {
    let data = request.Data()?;
    data.ShareCompleted(&TypedEventHandler::new(move |_, _| {
        reply(id, true);
        Ok(())
    }))?;
    data.ShareCanceled(&TypedEventHandler::new(move |_, _| {
        reply(id, false);
        Ok(())
    }))?;
    fill(&data, content)
}

fn offer(window: u64, content: Content, id: u32, reply: Reply) -> Result<()> {
    if let Some(last) = LAST.take() {
        let _ = last.manager.RemoveDataRequested(last.handler);
        if !last.asked.load(Relaxed) {
            (last.reply)(last.id, false);
        }
    }
    let manager = loom_win32_shell::share_manager(window)?;
    let (content, asked) = (Arc::new(content), Arc::new(AtomicBool::new(false)));
    let seen = asked.clone();
    let handler = manager.DataRequested(&TypedEventHandler::new(move |_, event: Ref<DataRequestedEventArgs>| {
        let request = event.ok()?.Request()?;
        let (deferral, content) = (request.GetDeferral()?, content.clone());
        seen.store(true, Relaxed);
        thread::spawn(move || {
            if let Err(error) = answer(&request, &content, id, reply) {
                let _ = request.FailWithDisplayText(&HSTRING::from(error.message()));
                reply(id, false);
            }
            deferral.Complete()
        });
        Ok(())
    }))?;
    LAST.set(Some(Share { manager, handler, asked, id, reply }));
    Ok(())
}

#[ffi_export]
pub fn loom_share_show(id: u32, window: u64, items: char_p::Ref<'_>, reply: extern "C" fn(u32, bool)) -> bool {
    let Some(content) = Content::read(items.to_str()) else { return false };
    let front = HWND::GetForegroundWindow().map_or(0, |front| front.ptr() as u64);
    (window == 0 || window == front) && loom_win32_shell::show_share(front).and_then(|()| offer(front, content, id, reply)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{env, fs, process, sync::Mutex};
    use winsafe::{
        PostQuitMessage, co,
        gui::{WindowMain, WindowMainOpts},
        prelude::*,
    };

    fn content(link: &str, files: &[&str]) -> Content {
        Content { title: "Title".into(), text: "Text 👋".into(), link: link.into(), files: files.iter().map(|path| path.to_string()).collect() }
    }

    #[test]
    fn items_become_text_a_link_and_files() {
        let shared = |items: &str| Content::read(&format!(r#"{{"items": [{items}]}}"#));
        let (link, other) = (r#"["uri", "https://telegram.org/blog"]"#, r#"["uri", "mailto:a@example.org"]"#);
        let content = shared(&format!(r#"["text", "\n \nFirst\r\nsecond"], {other}, {link}, {link}"#)).unwrap();
        assert_eq!(content.link, "https://telegram.org/blog");
        assert_eq!(content.text, "\n \nFirst\r\nsecond\nmailto:a@example.org\nhttps://telegram.org/blog");
        let content = shared(r#"["text", "caption"], ["file", "file:///C:/folder/a%20%231.txt"], ["file", "https://telegram.org/blog"]"#).unwrap();
        assert_eq!((content.text.as_str(), content.link.as_str()), ("caption", ""));
        assert_eq!(content.files, [r"C:\folder\a #1.txt"]);
        assert!(shared("").is_none() && shared(r#"["text"]"#).is_none() && Content::read("").is_none());
    }

    #[test]
    fn share_titles_prefer_a_filename_then_a_nonblank_line_then_the_link() {
        let link = "https://telegram.org/blog";
        let text = "\n \nFirst\r\nsecond\nmailto:a@example.org\nhttps://telegram.org/blog";
        assert_eq!(Content::new(text, link, vec![]).unwrap().title, "First");
        assert_eq!(Content::new(" \u{200D}\nReport", "", vec![]).unwrap().title, "Report");
        assert_eq!(Content::new("", link, vec![]).unwrap().title, link);
        assert_eq!(Content::new("caption", link, vec![r"C:\folder\a #1.txt".into(), r"C:\b.txt".into()]).unwrap().title, "a #1.txt");
        assert_eq!(Content::new("\u{a0}\u{2028}  One 👋 \u{85}two", "", vec![]).unwrap().title, "  One 👋 ");
        assert!(Content::new(" \n", "", vec![]).is_none());
    }

    #[test]
    fn text_links_and_files_reach_the_package() {
        let name = format!("loom-{}-東京 #1.txt", process::id());
        let path = env::temp_dir().join(&name);
        fs::write(&path, "file").unwrap();
        let data = DataPackage::new().unwrap();
        let filled = fill(&data, &content("https://telegram.org/blog?a=1#b", &[path.to_str().unwrap()]));
        let view = data.GetView().unwrap();
        let items = view.GetStorageItemsAsync().and_then(|items| items.join());
        fs::remove_file(&path).unwrap();
        filled.unwrap();
        assert_eq!(view.Properties().unwrap().Title().unwrap(), "Title");
        assert_eq!(view.GetTextAsync().unwrap().join().unwrap(), "Text 👋");
        assert_eq!(view.GetWebLinkAsync().unwrap().join().unwrap().AbsoluteUri().unwrap(), "https://telegram.org/blog?a=1#b");
        let names: Vec<_> = items.unwrap().into_iter().map(|item| item.Name().unwrap().to_string()).collect();
        assert_eq!(names, [name]);
    }

    #[test]
    fn a_missing_file_a_bad_link_and_a_foreign_window_are_refused() {
        extern "C" fn reply(_: u32, _: bool) {}
        let data = DataPackage::new().unwrap();
        assert!(fill(&data, &content("", &[r"C:\loom-missing\file.txt"])).is_err());
        assert!(fill(&data, &content("telegram.org", &[])).is_err());
        assert!(offer(HWND::GetDesktopWindow().ptr() as u64, content("", &[]), 1, reply).is_err());
    }

    #[test]
    fn a_second_share_of_a_window_answers_the_first() {
        static OFFERED: Mutex<Vec<Result<()>>> = Mutex::new(Vec::new());
        static ANSWERS: Mutex<Vec<(u32, bool)>> = Mutex::new(Vec::new());
        extern "C" fn reply(id: u32, shared: bool) {
            ANSWERS.lock().unwrap().push((id, shared));
        }
        let window = WindowMain::new(WindowMainOpts { style: co::WS::POPUP, size: (0, 0), ..Default::default() });
        let created = window.clone();
        window.on().wm_create(move |_| {
            let handle = created.hwnd().ptr() as u64;
            OFFERED.lock().unwrap().extend([1, 2].map(|id| offer(handle, content("", &[]), id, reply)));
            PostQuitMessage(0);
            Ok(0)
        });
        window.run_main(Some(co::SW::HIDE)).unwrap();
        assert_eq!(*OFFERED.lock().unwrap(), [Ok(()), Ok(())]);
        assert_eq!(*ANSWERS.lock().unwrap(), [(1, false)]);
    }
}
