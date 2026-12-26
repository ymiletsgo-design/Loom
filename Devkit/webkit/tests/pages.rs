#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

struct Engine {
    child: Child,
    stream: UnixStream,
    seen: Vec<Value>,
    size: (u32, u32),
    pixels: Vec<u8>,
    refused: &'static str,
}

const PAGE: &str = "<title>First</title><body style='margin:0;background:#fff'><button style='position:absolute;left:0;top:0;width:100px;height:40px' onclick=\"this.style.background='#f00';window.webkit.messageHandlers.app.postMessage({said:'click',count:3})\">b</button>\
<input style='position:absolute;left:0;top:50px;width:150px;height:30px' oninput=\"window.webkit.messageHandlers.app.postMessage({typed:this.value})\">\
<a href='app://site/second' style='position:absolute;left:0;top:100px;width:100px;height:40px;background:#0f0'>next</a>\
<div style='position:absolute;top:1000px'>low</div>\
<iframe sandbox='allow-scripts' style='display:none' src='app://site/frame'></iframe>";

const FORM: &str = "<body style='margin:0;font:16px monospace;background:#123'>\
<select style='position:absolute;left:10px;top:5px;width:100px;height:30px' onchange=\"window.webkit.messageHandlers.app.postMessage({chosen:this.value})\"><option>One<optgroup label=More><option disabled>Two<option value=3>Three</optgroup></select>\
<input id=line style='position:absolute;left:10px;top:50px;width:150px;height:30px;padding:0 4px;border:1px solid;font:inherit;background:#fff;color:#f00' oninput=\"window.webkit.messageHandlers.app.postMessage({typed:this.value,kind:event.inputType})\">\
<textarea id=text style='position:absolute;left:10px;top:90px;width:100px;height:60px;padding:0;border:0;font:inherit;line-height:20px'>one two three four</textarea>\
<div id=rich contenteditable style='position:absolute;left:120px;top:90px;width:70px;line-height:20px'>ab</div>\
<input id=pass type=password style='position:absolute;left:0;top:200px'>\
<iframe id=inner src='app://site/form-frame' style='position:absolute;left:30px;top:300px;border:0'></iframe>";

impl Engine {
    fn start(mut open: Value) -> Self {
        let (stream, other) = UnixStream::pair().unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_loom-webkit")).stdin(Stdio::from(OwnedFd::from(other))).stdout(Stdio::null()).spawn().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut engine = Self { child, stream, seen: Vec::new(), size: (0, 0), pixels: Vec::new(), refused: "refused" };
        engine.until("ready");
        for (name, value) in [("do", json!("open")), ("message", json!("app")), ("store", json!("private")), ("schemes", json!(["app"]))] {
            open[name] = value;
        }
        engine.send(open);
        engine.send(json!({"do": "size", "width": 200, "height": 160, "scale": 1}));
        engine
    }

    fn send(&mut self, mut command: Value) {
        command["page"] = 1.into();
        let text = command.to_string();
        self.stream.write_all(&(text.len() as u32).to_le_bytes()).unwrap();
        self.stream.write_all(text.as_bytes()).unwrap();
    }

    fn next(&mut self) -> Option<Value> {
        let mut head = [0; 5];
        self.stream.read_exact(&mut head).expect("the engine is silent");
        let mut body = vec![0; u32::from_le_bytes(head[..4].try_into().unwrap()) as usize];
        self.stream.read_exact(&mut body).unwrap();
        if head[4] == 1 {
            return Some(serde_json::from_slice(&body).unwrap());
        }
        let head: Vec<usize> = body[..28].chunks(4).map(|part| u32::from_le_bytes(part.try_into().unwrap()) as usize).collect();
        let [_, width, height, left, top, across, down] = head[..] else { unreachable!() };
        if self.size != (width as u32, height as u32) {
            self.size = (width as u32, height as u32);
            self.pixels = vec![0; width * height * 4];
        }
        for row in 0..down {
            let to = ((top + row) * width + left) * 4;
            self.pixels[to..to + across * 4].copy_from_slice(&body[28 + row * across * 4..][..across * 4]);
        }
        self.send(json!({"do": "shown"}));
        None
    }

    fn until(&mut self, event: &str) -> Value {
        self.wait(|seen| seen["event"] == event)
    }

    fn wait(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let Some(event) = self.next() else { continue };
            if event["event"] == "decide" {
                let allowed = !event["url"].as_str().unwrap().contains(self.refused);
                self.send(json!({"do": "answer", "question": event["question"], "value": allowed}));
            }
            if event["event"] == "resource" {
                let body = match event["url"].as_str().unwrap() {
                    "app://site/first" => PAGE,
                    "app://site/form" => FORM,
                    "app://site/form-frame" => "<body style='margin:0'><input style='position:absolute;left:20px;top:10px;width:80px;height:20px;padding:0;border:0'>",
                    "app://site/second" => "<title>Second</title>two",
                    "app://site/frame" => "<script>window.webkit.messageHandlers.app.postMessage({from:'frame'})</script>",
                    _ => "",
                };
                let answer = json!({"status": 200, "headers": {"Content-Type": "text/html"}, "body": glib::base64_encode(body.as_bytes()).as_str()});
                self.send(json!({"do": "answer", "question": event["question"], "value": answer}));
            }
            self.seen.push(event.clone());
            if wanted(&event) {
                return event;
            }
        }
    }

    fn load(&mut self, url: &str) {
        self.send(json!({"do": "load", "url": url}));
        self.until("finished");
    }

    fn order(&mut self) -> Vec<String> {
        let kept = ["address", "decide", "started", "redirected", "committed", "finished", "failed", "window"];
        self.seen.drain(..).filter_map(|event| event["event"].as_str().map(str::to_owned)).filter(|event| kept.contains(&event.as_str())).collect()
    }

    fn click(&mut self, x: u32, y: u32) {
        self.send(json!({"do": "pointer", "kind": 0, "x": x, "y": y}));
        for kind in [1, 2] {
            self.send(json!({"do": "pointer", "kind": kind, "x": x, "y": y, "button": 1, "clicks": 1}));
        }
    }

    fn call(&mut self, function: &str, arguments: Value, isolated: bool) -> Value {
        self.send(json!({"do": "call", "function": function, "arguments": arguments, "isolated": isolated, "call": 7}));
        self.wait(|event| event["event"] == "answer" && event["call"] == 7)
    }

    fn field(&mut self, focus: &str) -> Value {
        self.send(json!({"do": "run", "script": focus, "call": 8}));
        self.wait(|event| event["event"] == "field" && event["field"].is_object())["field"].clone()
    }

    fn color(&mut self, x: usize, y: usize, wanted: [u8; 3]) {
        for _ in 0..200 {
            let at = (y * self.size.0 as usize + x) * 4;
            if self.pixels.get(at..at + 3) == Some(&wanted) {
                return;
            }
            self.next();
        }
        panic!("the color did not change");
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
        let _ = self.child.wait();
    }
}

#[test]
fn a_page_is_drawn_and_takes_clicks_the_wheel_and_text() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/first");
    engine.color(180, 20, [255, 255, 255]);
    engine.color(90, 130, [0, 255, 0]);
    engine.send(json!({"do": "focus", "value": true}));
    engine.click(50, 20);
    let message = engine.wait(|event| event["event"] == "message" && event["body"]["said"] == "click");
    assert_eq!((&message["main"], &message["origin"], &message["body"]["count"]), (&json!(true), &json!("app://site"), &json!(3)));
    engine.color(5, 10, [0, 0, 255]);
    engine.click(50, 65);
    engine.wait(|event| event["event"] == "cursor" && event["shape"] == "text");
    let focused = engine.call("while (document.activeElement.tagName !== 'INPUT') await new Promise(requestAnimationFrame); await new Promise(done => setTimeout(done, 100)); return true", json!({}), false);
    assert_eq!(focused["value"], true);
    for text in ["h", "ж", "!"] {
        for down in [true, false] {
            engine.send(json!({"do": "key", "key": text, "text": text, "down": down}));
        }
    }
    engine.wait(|event| event["body"]["typed"] == "hж!");
    engine.send(json!({"do": "key", "key": "backspace", "down": true}));
    engine.wait(|event| event["body"]["typed"] == "hж");
    engine.send(json!({"do": "wheel", "x": 180, "y": 80, "dx": 0, "dy": 2}));
    let moved = engine.call("while (!window.scrollY) await new Promise(requestAnimationFrame); return true", json!({}), false);
    assert_eq!(moved["value"], true);
}

#[test]
fn a_frame_in_a_sandbox_has_no_origin() {
    let mut engine = Engine::start(json!({}));
    engine.send(json!({"do": "load", "url": "app://site/first"}));
    let message = engine.wait(|event| event["body"]["from"] == "frame");
    assert_eq!((&message["main"], &message["origin"]), (&json!(false), &Value::Null));
}

#[test]
fn loads_links_and_history_come_in_order() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/first");
    let order = engine.order();
    assert_eq!(order.first().map(String::as_str), Some("address"), "{order:?}");
    engine.click(50, 120);
    engine.until("finished");
    let link = engine.seen.iter().find(|event| event["event"] == "decide").unwrap();
    assert_eq!((&link["link"], &link["window"], &link["url"]), (&json!(true), &json!(false), &json!("app://site/second")));
    let order = engine.order();
    let at = |name: &str| order.iter().position(|event| event == name).unwrap();
    assert!(at("decide") < at("started") && at("started") < at("committed") && at("committed") < at("finished"), "{order:?}");
    engine.send(json!({"do": "back"}));
    engine.until("finished");
    let history = engine.seen.iter().rfind(|event| event["event"] == "history").unwrap().clone();
    assert_eq!((history["back"].as_array().unwrap().len(), history["forward"].as_array().unwrap().len()), (0, 1));
    engine.send(json!({"do": "go", "item": history["forward"][0]}));
    engine.wait(|event| event["event"] == "address" && event["url"] == "app://site/second");
}

#[test]
fn refused_pages_leave_the_old_address() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/first");
    engine.order();
    engine.send(json!({"do": "load", "url": "app://site/refused"}));
    engine.until("decide");
    let address = engine.wait(|event| event["event"] == "address" && event["url"] == "app://site/first");
    assert!(address["url"].is_string());
}

#[test]
fn scripts_return_values_and_errors() {
    let mut engine = Engine::start(json!({"scripts": [{"source": "window.early = document.title", "end": false, "main": true}, {"source": "window.late = document.title", "end": true, "main": true}]}));
    engine.load("app://site/second");
    assert_eq!(engine.call("return [a + b, window.early, window.late]", json!({"a": 1, "b": 2}), false)["value"], json!([3, "", "Second"]));
    assert_eq!(engine.call("return typeof window.late", json!({}), true)["value"], "undefined");
    assert_eq!(engine.call("return undefined", json!({}), false)["value"], Value::Null);
    assert!(engine.call("throw new Error('no')", json!({}), false)["error"].as_str().unwrap().contains("no"));
    engine.send(json!({"do": "run", "script": "({a: [1, 'x']})", "call": 8}));
    assert_eq!(engine.until("answer")["value"], json!({"a": [1, "x"]}));
    for (text, found) in [("tw", true), ("zebra", false)] {
        engine.send(json!({"do": "find", "text": text, "call": 9}));
        assert_eq!(engine.wait(|event| event["event"] == "answer" && event["call"] == 9)["value"], found);
    }
}

#[test]
fn a_page_tells_when_an_element_fills_the_screen() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/second");
    engine.send(json!({"do": "focus", "value": true}));
    for leaves in [json!({"do": "key", "key": "escape", "down": true}), json!({"do": "load", "url": "app://site/first"})] {
        engine.call("while (document.fullscreenElement) await new Promise(requestAnimationFrame); await document.body.requestFullscreen()", json!({}), false);
        engine.send(leaves);
        engine.wait(|event| event["event"] == "fullscreen" && event["value"] == false);
    }
    let told: Vec<bool> = engine.seen.iter().filter(|event| event["event"] == "fullscreen").map(|event| event["value"] == true).collect();
    assert_eq!(told, [true, false, true, false]);
}

#[test]
fn dialogs_and_windows_are_asked_for() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/second");
    engine.send(json!({"do": "run", "script": "window.sure = confirm('Sure?')", "call": 1}));
    let asked = engine.until("confirm");
    assert_eq!(asked["text"], "Sure?");
    engine.send(json!({"do": "answer", "question": asked["question"], "value": true}));
    assert_eq!(engine.until("answer")["value"], true);
    engine.send(json!({"do": "run", "script": "prompt('x') === null", "call": 2}));
    assert_eq!(engine.until("answer")["value"], true);
    engine.send(json!({"do": "run", "script": "window.open('app://site/other') === null", "call": 3}));
    assert_eq!(engine.until("window")["url"], "app://site/other");
}

fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            thread::spawn(move || {
                let mut request = [0; 4096];
                let count = stream.read(&mut request).unwrap_or(0);
                let request = String::from_utf8_lossy(&request[..count]).into_owned();
                let (status, headers) = match request.split(' ').nth(1) {
                    Some("/moved") => ("302 Found", "Location: /page\r\n"),
                    Some("/lost") => ("302 Found", "Location: /refused\r\n"),
                    Some("/file") => ("200 OK", "Content-Type: application/zip\r\n"),
                    Some("/slow") => {
                        thread::sleep(Duration::from_secs(30));
                        ("200 OK", "")
                    }
                    _ => ("200 OK", "Content-Type: text/html\r\n"),
                };
                let _ = write!(stream, "HTTP/1.1 {status}\r\n{headers}Content-Length: 2\r\nConnection: close\r\n\r\nhi");
            });
        }
    });
    port
}

#[test]
fn redirects_downloads_and_stops_end_as_on_the_mac() {
    let port = serve();
    let site = |path: &str| format!("http://127.0.0.1:{port}/{path}");
    let mut engine = Engine::start(json!({}));
    engine.load(&site("moved"));
    let order = engine.order();
    assert!(order.iter().any(|event| event == "redirected"), "{order:?}");
    for (path, reason) in [("lost", "interrupted"), ("file", "interrupted")] {
        engine.send(json!({"do": "load", "url": site(path)}));
        let failed = engine.until("failed");
        assert_eq!((&failed["reason"], &failed["committed"]), (&json!(reason), &json!(false)), "{path}");
    }
    engine.send(json!({"do": "load", "url": site("slow")}));
    engine.until("started");
    engine.send(json!({"do": "stop"}));
    assert_eq!(engine.until("failed")["reason"], "cancelled");
    engine.send(json!({"do": "load", "url": "http://nowhere.invalid/"}));
    assert_eq!(engine.until("failed")["reason"], "hostNotFound");
    engine.send(json!({"do": "load", "url": "file:///nowhere"}));
    assert_eq!(engine.until("failed")["reason"], "fileNotFound");
}

fn boxes(helper: u32) -> Vec<(String, bool)> {
    let processes: Vec<(u32, u32, String)> = std::fs::read_dir("/proc")
        .unwrap()
        .filter_map(|entry| {
            let id = entry.ok()?.file_name().to_str()?.parse().ok()?;
            let status = std::fs::read_to_string(format!("/proc/{id}/status")).ok()?;
            let field = |name: &str| status.lines().find_map(|line| line.strip_prefix(name)).map(|value| value.trim().to_owned());
            Some((id, field("PPid:")?.parse().ok()?, field("Name:")?))
        })
        .collect();
    let mut family = vec![helper];
    let mut seen = 0;
    while seen < family.len() {
        let current = family[seen];
        family.extend(processes.iter().filter(|(_, parent, _)| *parent == current).map(|(id, ..)| *id));
        seen += 1;
    }
    let depth = |id: u32| std::fs::read_to_string(format!("/proc/{id}/status")).ok().and_then(|status| status.lines().find_map(|line| line.strip_prefix("NSpid:").map(|ids| ids.split_whitespace().count())));
    processes.iter().filter(|(id, ..)| family.contains(id)).map(|(id, _, name)| (name.clone(), depth(*id) > depth(helper))).collect()
}

#[test]
fn every_page_runs_in_the_sandbox() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/first");
    let boxes = boxes(engine.child.id());
    let pages: Vec<_> = boxes.iter().filter(|(name, _)| name.starts_with("WebKitWebProces")).collect();
    assert!(!pages.is_empty() && pages.iter().all(|(_, is_boxed)| *is_boxed), "{boxes:?}");
}

#[test]
fn without_the_sandbox_no_page_opens() {
    for (name, value) in [("WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "1"), ("PATH", "/nowhere")] {
        let (mut stream, other) = UnixStream::pair().unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_loom-webkit")).env(name, value).stdin(Stdio::from(OwnedFd::from(other))).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
        let mut told = Vec::new();
        stream.read_to_end(&mut told).unwrap();
        assert!(told.is_empty(), "{name}");
        assert!(!child.wait().unwrap().success(), "{name}");
    }
}

#[test]
fn a_list_offers_its_entries_and_takes_a_choice() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/form");
    engine.send(json!({"do": "focus", "value": true}));
    for index in [json!(null), json!(3)] {
        engine.click(50, 20);
        let offered = engine.wait(|event| event["event"] == "options" && event["entries"] != json!([]));
        let entry = |title: &str, enabled: bool, header: bool, checked: bool| json!({"title": title, "enabled": enabled, "header": header, "checked": checked});
        assert_eq!(offered["entries"], json!([entry("One", true, false, true), entry("More", false, true, false), entry("Two", false, false, false), entry("Three", true, false, false)]));
        assert_eq!([&offered["x"], &offered["y"], &offered["width"], &offered["height"]], [10, 5, 100, 30]);
        engine.send(json!({"do": "choose", "index": index}));
    }
    engine.wait(|event| event["body"]["chosen"] == "3");
    assert!(!engine.seen.iter().any(|event| event["body"]["chosen"] == "One"));
}

#[test]
fn a_page_tells_where_text_is_typed_and_takes_composed_text() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/form");
    engine.send(json!({"do": "focus", "value": true}));
    let near = |field: &Value, x: f64, y: f64| (field["x"].as_f64().unwrap() - x).abs() < 2.0 && (field["y"].as_f64().unwrap() - y).abs() < 6.0;
    let empty = engine.field("line.focus()");
    assert!(near(&empty, 15.0, 56.0), "{empty}");
    assert_eq!((&empty["color"], &empty["fill"], &empty["size"], &empty["secret"]), (&json!("rgb(255, 0, 0)"), &json!("rgb(255, 255, 255)"), &json!(16), &json!(false)));
    engine.send(json!({"do": "commit", "text": "日本"}));
    engine.wait(|event| event["body"]["typed"] == "日本");
    let after = engine.wait(|event| event["event"] == "field" && event["field"]["x"].as_f64().is_some_and(|x| x > 30.0))["field"].clone();
    assert!(near(&after, 47.0, 56.0), "{after}");
    let wrapped = engine.field("text.focus(); text.setSelectionRange(8, 8)");
    assert!(near(&wrapped, 10.0, 110.0), "{wrapped}");
    let rich = engine.field("rich.focus(); getSelection().collapse(rich.firstChild, 2)");
    assert!(rich["x"].as_f64().unwrap() > 130.0 && near(&rich, rich["x"].as_f64().unwrap(), 90.0), "{rich}");
    assert_eq!(engine.field("pass.focus()")["secret"], true);
    let inner = engine.field("inner.focus(); inner.contentDocument.querySelector('input').focus()");
    assert!(near(&inner, 50.0, 310.0), "{inner}");
    engine.send(json!({"do": "run", "script": "document.activeElement.blur()", "call": 9}));
    engine.wait(|event| event["event"] == "field" && event["field"].is_null());
}

fn copied_with_sentinel(engine: &mut Engine, cuts: bool) -> Vec<Value> {
    engine.seen.clear();
    engine.send(json!({"do": "copy", "cuts": cuts}));
    assert_eq!(engine.call("return true", json!({}), true)["value"], true);
    assert_eq!(engine.call("line.focus(); line.value = 'copy-sentinel'; line.select(); return document.activeElement === line", json!({}), false)["value"], true);
    engine.send(json!({"do": "copy"}));
    engine.wait(|event| event["event"] == "copied" && event["text"] == "copy-sentinel");
    engine.seen.iter().filter(|event| event["event"] == "copied").map(|event| event["text"].clone()).collect()
}

#[test]
fn copies_selection_inside_a_same_origin_frame() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/form");
    engine.send(json!({"do": "focus", "value": true}));
    let focus = engine.call("const doc = inner.contentDocument, field = doc.querySelector('input'); field.value = 'pre nested post'; field.focus(); field.setSelectionRange(4, 10); return [document.activeElement === inner, doc.activeElement === field, field.value.slice(field.selectionStart, field.selectionEnd)]", json!({}), false);
    assert_eq!(focus["value"], json!([true, true, "nested"]));
    assert_eq!(copied_with_sentinel(&mut engine, false), vec![json!("nested"), json!("copy-sentinel")], "focused iframe copy");
}

#[test]
fn copies_nested_frames_and_cuts_the_still_focused_field() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/form");
    engine.send(json!({"do": "focus", "value": true}));
    let focus = engine.call("line.value = 'untouched'; const doc = inner.contentDocument, deep = doc.createElement('iframe'); deep.id = 'deep'; deep.src = 'app://site/form-frame'; await new Promise(done => { deep.onload = done; doc.body.append(deep); }); const nested = deep.contentDocument, field = nested.querySelector('input'); field.value = 'pre nested post'; field.focus(); field.setSelectionRange(4, 10); return [document.activeElement === inner, doc.activeElement === deep, nested.activeElement === field]", json!({}), false);
    assert_eq!(focus["value"], json!([true, true, true]));
    engine.send(json!({"do": "copy", "cuts": true}));
    assert_eq!(engine.until("copied")["text"], "nested");
    let after = engine.call("const field = inner.contentDocument.getElementById('deep').contentDocument.querySelector('input'); for (let i = 0; i !== 30 && field.value === 'pre nested post'; ++i) await new Promise(done => setTimeout(done, 10)); return [field.value, field.ownerDocument.activeElement === field, line.value]", json!({}), false);
    assert_eq!(after["value"], json!(["pre  post", true, "untouched"]));

    let rich = engine.call("const doc = inner.contentDocument, edit = doc.createElement('div'); edit.contentEditable = 'true'; edit.textContent = 'pre rich post'; doc.body.append(edit); edit.focus(); const range = doc.createRange(); range.setStart(edit.firstChild, 4); range.setEnd(edit.firstChild, 8); doc.getSelection().removeAllRanges(); doc.getSelection().addRange(range); return [document.activeElement === inner, doc.activeElement === edit, doc.getSelection().toString()]", json!({}), false);
    assert_eq!(rich["value"], json!([true, true, "rich"]));
    assert_eq!(copied_with_sentinel(&mut engine, false), vec![json!("rich"), json!("copy-sentinel")]);
    let top = engine.call("rich.focus(); rich.textContent = 'top rich'; const range = document.createRange(); range.selectNodeContents(rich); getSelection().removeAllRanges(); getSelection().addRange(range); return getSelection().toString()", json!({}), false);
    assert_eq!(top["value"], "top rich");
    assert_eq!(copied_with_sentinel(&mut engine, false), vec![json!("top rich"), json!("copy-sentinel")]);
}

#[test]
fn copy_and_cut_ignore_password_inaccessible_and_empty_selections() {
    let mut engine = Engine::start(json!({}));
    engine.load("app://site/form");
    engine.send(json!({"do": "focus", "value": true}));
    for cuts in [false, true] {
        let focused = engine.call("const doc = inner.contentDocument, field = doc.querySelector('input'); field.type = 'password'; field.value = 'synthetic-only'; field.focus(); field.select(); return [document.activeElement === inner, doc.activeElement === field]", json!({}), false);
        assert_eq!(focused["value"], json!([true, true]));
        assert_eq!(copied_with_sentinel(&mut engine, cuts), vec![json!("copy-sentinel")]);
        assert_eq!(engine.call("return inner.contentDocument.querySelector('input').value", json!({}), false)["value"], "synthetic-only");
    }
    for kind in ["number", "text"] {
        let focused = engine.call("const doc = inner.contentDocument, field = doc.querySelector('input'); field.type = kind; field.value = '42'; field.focus(); if (kind === 'text') field.setSelectionRange(1, 1); return [doc.activeElement === field, field.selectionStart, field.selectionEnd]", json!({"kind": kind}), false);
        assert_eq!(focused["value"], if kind == "number" { json!([true, null, null]) } else { json!([true, 1, 1]) });
        assert_eq!(copied_with_sentinel(&mut engine, true), vec![json!("copy-sentinel")]);
        assert_eq!(engine.call("return inner.contentDocument.querySelector('input').value", json!({}), false)["value"], "42");
    }

    let opaque = engine.call("const frame = document.createElement('iframe'); frame.id = 'opaque'; frame.setAttribute('sandbox', 'allow-scripts'); frame.srcdoc = '<input value=synthetic>'; await new Promise(done => { frame.onload = done; document.body.append(frame); }); frame.focus(); return [document.activeElement === frame, frame.contentDocument === null]", json!({}), false);
    assert_eq!(opaque["value"], json!([true, true]));
    assert_eq!(copied_with_sentinel(&mut engine, true), vec![json!("copy-sentinel")]);
}
