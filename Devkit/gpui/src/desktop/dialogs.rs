use super::{
    dialog_rules::{self, DialogFields, DialogInput},
    file_name::without_variables,
    page_json::{Json, Parts},
};
use safer_ffi::prelude::*;
use std::{
    cell::Cell,
    collections::HashMap,
    env, panic,
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
};
use winsafe::{
    CoCreateInstance, CoInitializeEx, EnumThreadWindows, EnumWindows, GetCurrentProcessId, GetCurrentThreadId, GetLongPathName, HWND, HrResult, IBindCtx,
    IFileOpenDialog, IFileSaveDialog, IShellItem, IUnknown, SHCreateItemFromParsingName, co, prelude::*,
};

const CANCEL_CHECK: u32 = 50;
const QUERY_CLASSES_64: u32 = 0x0101;
const OPTIONS: [co::FOS; 8] = [
    co::FOS::OVERWRITEPROMPT,
    co::FOS::STRICTFILETYPES,
    co::FOS::NOCHANGEDIR,
    co::FOS::PICKFOLDERS,
    co::FOS::FORCEFILESYSTEM,
    co::FOS::ALLOWMULTISELECT,
    co::FOS::PATHMUSTEXIST,
    co::FOS::FILEMUSTEXIST,
];

type Event = extern "C" fn(u32, u32, char_p::Raw);

struct Request {
    save: bool,
    owner: u64,
    fields: DialogFields,
}

static CANCELLED: Mutex<Option<HashMap<u32, bool>>> = Mutex::new(None);

thread_local! {
    static SHOWN: Cell<u32> = const { Cell::new(0) };
}

fn lock() -> MutexGuard<'static, Option<HashMap<u32, bool>>> {
    CANCELLED.lock().unwrap_or_else(PoisonError::into_inner)
}

fn is_cancelled(id: u32) -> bool {
    lock().as_ref().and_then(|dialogs| dialogs.get(&id).copied()).unwrap_or(true)
}

pub(super) fn emit(event: impl FnOnce(u32, u32, char_p::Ref<'_>), id: u32, kind: u32, text: &str) -> bool {
    char_p::Box::try_from(text.to_owned()).map(|text| event(id, kind, text.as_ref())).is_ok()
}

fn options(bits: u32) -> co::FOS {
    OPTIONS.into_iter().filter(|option| bits & option.raw() != 0).fold(co::FOS::default(), |all, option| all | option)
}

fn owner(handle: u64) -> HrResult<HWND> {
    let mut found = None;
    let process = GetCurrentProcessId();
    EnumWindows(|window| {
        if window.ptr() as u64 == handle && window.GetWindowThreadProcessId().1 == process {
            found = Some(window);
        }
        found.is_none()
    })
    .ok();
    found.ok_or(co::HRESULT::E_INVALIDARG)
}

extern "system" fn close_when_cancelled(_: HWND, _: co::WM, _: usize, _: u32) {
    if !is_cancelled(SHOWN.get()) {
        return;
    }
    EnumThreadWindows(GetCurrentThreadId(), |window| {
        if window.IsWindowVisible() && window.IsWindowEnabled() {
            window.EndDialog(co::DLGID::CANCEL.raw() as isize).ok();
        }
        true
    })
    .ok();
}

fn show(id: u32, dialog: &impl shell_IFileDialog, request: &Request) -> HrResult<bool> {
    let fields = &request.fields;
    dialog.SetOptions(options(fields.options))?;
    if !fields.filters.is_empty() {
        dialog.SetFileTypes(&fields.filters)?;
    }
    if !fields.extension.is_empty() {
        dialog.SetDefaultExtension(&fields.extension)?;
    }
    if !fields.title.is_empty() {
        dialog.SetTitle(&fields.title)?;
    }
    if !fields.button.is_empty() {
        dialog.SetOkButtonLabel(&fields.button)?;
    }
    if !fields.name.is_empty() {
        dialog.SetFileName(&without_variables(&fields.name, |name| env::var_os(name).is_some()))?;
    }
    if !fields.folder.is_empty()
        && let Ok(folder) = SHCreateItemFromParsingName::<IShellItem>(&fields.folder, None::<&IBindCtx>)
    {
        dialog.SetFolder(&folder).ok();
    }
    let owner = if request.owner == 0 { HWND::NULL } else { owner(request.owner)? };
    SHOWN.set(id);
    let timer = HWND::NULL.SetTimer(0, CANCEL_CHECK, Some(close_when_cancelled)).map_err(|error| error.to_hresult())?;
    let chosen = if is_cancelled(id) { Ok(false) } else { dialog.Show(&owner) };
    HWND::NULL.KillTimer(timer).ok();
    if is_cancelled(id) { Ok(false) } else { chosen }
}

fn path(item: IShellItem) -> HrResult<String> {
    let path = item.GetDisplayName(co::SIGDN::FILESYSPATH)?;
    if path.as_bytes().get(1..3) == Some(b":\\") {
        return Ok(GetLongPathName(&path).unwrap_or(path));
    }
    Ok(path)
}

fn run(id: u32, request: &Request) -> HrResult<Option<Vec<String>>> {
    let _apartment = CoInitializeEx(co::COINIT::APARTMENTTHREADED | co::COINIT::DISABLE_OLE1DDE)?;
    let (outer, context) = (None::<&IUnknown>, co::CLSCTX::INPROC_SERVER);
    if request.save {
        let dialog = CoCreateInstance::<IFileSaveDialog>(&co::CLSID::FileSaveDialog, outer, context)?;
        return if show(id, &dialog, request)? { Ok(Some(vec![dialog.GetResult()?.GetDisplayName(co::SIGDN::FILESYSPATH)?])) } else { Ok(None) };
    }
    let dialog = CoCreateInstance::<IFileOpenDialog>(&co::CLSID::FileOpenDialog, outer, context)?;
    if !show(id, &dialog, request)? {
        return Ok(None);
    }
    dialog.GetResults()?.iter()?.map(|item| path(item?)).collect::<HrResult<_>>().map(Some)
}

fn finish(id: u32, mut event: impl FnMut(u32, u32, char_p::Ref<'_>), paths: Option<Option<Vec<String>>>) {
    match paths {
        Some(Some(paths)) if !paths.is_empty() && emit(&mut event, id, 1, &paths.join("\n")) => {}
        Some(None) => { emit(event, id, 2, ""); }
        _ => { emit(event, id, 3, ""); }
    }
}

fn read(text: &str) -> Option<(bool, DialogFields)> {
    let parts = Parts::read(text)?;
    let (word, is) = (|name| parts.text(name).unwrap_or_default(), |name| parts.flag(name) == Some(true));
    let words = |name| parts.get(name).and_then(Json::items).map(|items| items.iter().filter_map(Json::text).collect::<Vec<_>>());
    let (title, button, folder, name) = (word("title"), word("button"), word("folder"), word("name"));
    let (extensions, types) = (words("extensions"), words("types").unwrap_or_default());
    let input = DialogInput {
        save: is("save"),
        options: (if !is("files") && is("folders") { co::FOS::PICKFOLDERS.raw() } else { 0 }) | (if is("multiple") { co::FOS::ALLOWMULTISELECT.raw() } else { 0 }),
        title: &title,
        button: &button,
        folder: &folder,
        name: &name,
        extensions: extensions.as_ref().map(|words| words.iter().map(String::as_str).collect()),
        types: types.iter().map(String::as_str).collect(),
    };
    Some((input.save, input.fields()))
}

#[ffi_export]
pub fn loom_dialog_show(id: u32, owner: u64, request: char_p::Ref<'_>, event: Event) -> bool {
    let Some((save, fields)) = read(request.to_str()) else { return false };
    let request = Request { save, owner, fields };
    lock().get_or_insert_default().insert(id, false);
    let started = thread::Builder::new().name("loom-dialog".into()).spawn(move || {
        let paths = panic::catch_unwind(|| run(id, &request).ok()).ok().flatten();
        let paths = paths.and_then(|result| match result {
            Some(paths) => dialog_rules::selection(paths, save, request.fields.options).map(Some),
            None => Some(None),
        });
        lock().as_mut().map(|dialogs| dialogs.remove(&id));
        finish(id, |id, kind, text| event(id, kind, text.into()), paths);
    });
    if started.is_err() {
        lock().as_mut().map(|dialogs| dialogs.remove(&id));
    }
    started.is_ok()
}

#[ffi_export]
pub fn loom_dialog_cancel(id: u32) {
    if let Some(cancelled) = lock().as_mut().and_then(|dialogs| dialogs.get_mut(&id)) {
        *cancelled = true;
    }
}

#[ffi_export]
pub fn loom_file_association(
    value: char_p::Ref<'_>,
    extension: bool,
    reply: extern "C" fn(char_p::Raw) -> *mut std::ffi::c_char,
) -> *mut std::ffi::c_char {
    dialog_rules::association(value.to_str(), extension, |path, name| {
        windows_registry::CLASSES_ROOT.options().access(QUERY_CLASSES_64).open(path).ok()?.get_string(name).ok()
    })
    .and_then(|text| char_p::Box::try_from(text).ok())
    .map_or(std::ptr::null_mut(), |text| reply(text.as_ref().into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::test_folder::TestFolder;
    use winsafe::{HFINDFILE, WIN32_FIND_DATA};

    #[test]
    fn a_long_selection_keeps_the_filesystem_name_instead_of_its_dos_alias() {
        let folder = TestFolder::new();
        let directories = "a long directory name for a Windows file dialog selection/".repeat(5);
        let name = format!("{directories}отчёт.версия 2 🧪.txt");
        folder.write(&name, "selected");
        let file = std::fs::canonicalize(folder.path(&name)).unwrap();
        let verbatim = file.to_str().unwrap();
        let expected = verbatim.strip_prefix(r"\\?\").unwrap();
        assert!(expected.encode_utf16().count() > 260);

        let mut data = WIN32_FIND_DATA::default();
        let (_search, found) = HFINDFILE::FindFirstFile(verbatim, &mut data).unwrap();
        assert!(found);
        if data.cAlternateFileName().is_empty() {
            return;
        }

        let _apartment = CoInitializeEx(co::COINIT::APARTMENTTHREADED).unwrap();
        let parent = expected.rsplit_once('\\').unwrap().0;
        for expected in [expected, parent] {
            let item = SHCreateItemFromParsingName::<IShellItem>(expected, None::<&IBindCtx>).unwrap();
            assert_eq!(path(item).unwrap(), expected);
        }
    }

    #[test]
    fn a_request_is_read_as_the_app_wrote_it() {
        let known = |text: &str| read(text).map(|(save, fields)| (save, fields.options, fields.title, fields.button, fields.name, fields.extension, fields.filters));
        let open = known(r#"{"files":true,"folders":true,"multiple":true,"title":"Choose","button":"A & B","name":"no","extensions":["txt","a\u0000b","a\nb"]}"#);
        let filters = vec![("*.txt".to_owned(), "*.txt".to_owned())];
        assert_eq!(open, Some((false, 0x1a48, "Choose".into(), "A && B".into(), "".into(), "".into(), filters.clone())));
        let save = known(r#"{"save":true,"title":"a\u0000b","name":"a\u0000b","extensions":["txt"],"folder":null}"#);
        assert_eq!(save, Some((true, 0x84e, "".into(), "".into(), "a_b.txt".into(), "txt".into(), filters)));
        assert_eq!(known(r#"{"folders":true}"#).map(|fields| fields.1), Some(0x1868));
        assert_eq!(known(r#"{"files":true,"types":["public.movie"]}"#).map(|fields| fields.6.len()), Some(1));
        assert_eq!([r#"{"files":true}"#, r#"{"save":true}"#].map(|text| known(text).map(|fields| fields.6.len())), [Some(0); 2]);
        assert!(["", "[]", "{"].into_iter().all(|text| known(text).is_none()));
    }

    #[test]
    fn a_dialog_answers_once_for_the_whole_selection_or_for_no_selection() {
        let mut answers = Vec::new();
        let mut record = |id, kind, text: char_p::Ref<'_>| answers.push((id, kind, text.to_string()));
        finish(1, &mut record, Some(Some(vec!["two words".into(), "東京".into()])));
        finish(2, &mut record, Some(None));
        finish(3, &mut record, None);
        finish(4, &mut record, Some(Some(vec!["ok".into(), "bad\0path".into()])));
        finish(5, &mut record, Some(Some(Vec::new())));
        assert_eq!(answers, [(1, 1, "two words\n東京".into()), (2, 2, "".into()), (3, 3, "".into()), (4, 3, "".into()), (5, 3, "".into())]);
    }

    #[test]
    fn a_dialog_cancels_through_its_export() {
        let id = u32::MAX;
        lock().get_or_insert_default().insert(id, false);
        assert!(!is_cancelled(id));
        loom_dialog_cancel(id);
        let cancelled = lock().as_mut().and_then(|dialogs| dialogs.remove(&id));
        assert_eq!(cancelled, Some(true));
    }

    #[test]
    fn only_known_options_reach_the_dialog() {
        assert_eq!(options(u32::MAX).raw(), 0x1a6e);
    }
}
