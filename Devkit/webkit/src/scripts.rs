use serde_json::{Value, json};

pub const WORLD: &str = "loom";
pub const SELECTED: &str = "(() => { let doc = document, field = doc.activeElement; \
    while (field && (field.tagName === 'IFRAME' || field.tagName === 'FRAME')) { \
        const nested = field.contentDocument; if (!nested) return ''; doc = nested; field = doc.activeElement; } \
    if (field && typeof field.value === 'string' && 'selectionStart' in field) \
    return field.type === 'password' || field.selectionStart === null ? '' : field.value.slice(field.selectionStart, field.selectionEnd); \
    return doc.getSelection()?.toString() ?? ''; })()";
pub const CARET: &str = "loom-caret";
const EVENT: &str = "loom-message";

pub fn page_side(name: &str) -> String {
    let (name, event) = (json!(name), json!(EVENT));
    format!(
        "(() => {{ const send = window.dispatchEvent.bind(window), Message = CustomEvent, text = JSON.stringify; \
         const handler = Object.freeze({{ postMessage(body) {{ send(new Message({event}, {{ detail: text(body) ?? 'null' }})); }} }}); \
         const value = Object.freeze({{ messageHandlers: Object.freeze({{ [{name}]: handler }}) }}); \
         Object.defineProperty(window, 'webkit', {{ value, configurable: false, writable: false }}); }})()"
    )
}

pub fn engine_side(name: &str) -> String {
    let (name, event) = (json!(name), json!(EVENT));
    format!(
        "window.addEventListener({event}, event => {{ if (typeof event.detail !== 'string') return; \
         window.webkit.messageHandlers[{name}].postMessage(JSON.stringify({{ body: event.detail, main: window === window.top, \
         origin: self.origin === 'null' ? null : self.origin }})); }}, true)"
    )
}

pub fn caret_side() -> String {
    include_str!("caret.js").replace("NAME", &json!(CARET).to_string())
}

pub fn called(function: &str, arguments: &Value) -> String {
    let empty = serde_json::Map::new();
    let given = arguments.as_object().unwrap_or(&empty);
    let names: Vec<&str> = given.keys().map(String::as_str).collect();
    let values: Vec<&Value> = given.values().collect();
    format!("const value = await (async function({}) {{ {function}\n }})(...{}); return JSON.stringify(value === undefined ? null : value);", names.join(", "), json!(values))
}
