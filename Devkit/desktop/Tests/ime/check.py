import pathlib
import re
import struct
import subprocess
import sys
import tempfile
import zlib

FIELD = re.compile(r'LoomDesktop: field (\d+) (secure|".*") selection (\d+)\.\.(\d+) marked (none|\d+\.\.\d+) undo (\d+) caret (\S+) (\S+) (\S+) (\S+)$')
STEP = re.compile(r"LoomDesktop: step (.+)$")
WAYLAND = re.compile(r"set_cursor_rectangle\((-?\d+), (-?\d+), (-?\d+), (-?\d+)\)")
WINDOWS = re.compile(r"LoomDesktop: native caret (-?\d+) (-?\d+) (-?\d+) (-?\d+)$")


REPLAYS = {
    "commit": (["--type", "ab", "--key", "left", "--preedit", "に@1,1", "--preedit", "日本@0,2", "--commit", "日本"], '"a日本b"', 3, 3, 2),
    "cancel": (["--type", "ab", "--key", "left", "--preedit", "にほん", "--preedit", ""], '"ab"', 1, 1, 1),
    "escape": (["--type", "ab", "--preedit", "にほん", "--key", "escape"], '"ab"', 2, 2, 1),
    "undo": (["--type", "a", "--preedit", "にほん", "--commit", "日本", "--key", "UNDO"], '"a"', 1, 1, 1),
    "undo-preedit": (["--type", "a", "--preedit", "にほん", "--key", "UNDO"], '"a"', 1, 1, 1),
    "combining": (["--type", "e", "--commit", "\u0301", "--commit", "x"], '"e\u0301x"', 3, 3, 1),
    "emoji": (["--commit", "👨‍👩‍👧", "--commit", "😀", "--key", "backspace", "--key", "left", "--key", "right"], '"👨‍👩‍👧"', 8, 8, 2),
    "selection": (["--commit", "abc", "--key", "shift-left", "--preedit", "に", "--commit", "二"], '"ab二"', 3, 3, 2),
    "preedit-caret": (["--commit", "東京", "--preedit", "にほん@1,1"], '"東京にほん"', 3, 3, 1),
}

ROWS = "abcd\nabcd\nabcd"
LINES = {
    "up": (ROWS, ["up"], 9, 9),
    "column": ("abcd\n\nabcd", ["up", "up"], 4, 4),
    "past-first": (ROWS, ["up", "up", "up"], 0, 0),
    "past-last": (ROWS, ["up", "home", "down", "down"], 14, 14),
    "home": (ROWS, ["up", "home"], 5, 5),
    "end": (ROWS, ["up", "home", "end"], 9, 9),
    "extend": (ROWS, ["shift-up", "shift-home"], 14, 5),
    "document": (ROWS, ["START"], 0, 0),
    "page": ("\n".join(["abcd"] * 12), ["pageup"], 34, 34),
}

if sys.platform == "win32":
    LINES.update({
        "paragraph up": (ROWS, ["ctrl-up"], 10, 10),
        "previous paragraph": (ROWS, ["ctrl-up", "ctrl-up"], 5, 5),
        "next paragraph": (ROWS, ["START", "ctrl-down"], 5, 5),
        "extend up": ("раз\nдва\nтри", ["ctrl-shift-up"], 11, 8),
        "extend down": ("😀a\n\nb", ["START", "ctrl-shift-down"], 0, 4),
        "empty paragraph": ("a\n\nb", ["START", "ctrl-down", "ctrl-down"], 3, 3),
        "wrapped paragraph": ("abc\n" + "word " * 40, ["ctrl-up"], 4, 4),
        "document end": (ROWS, ["START", "ctrl-end"], 14, 14),
    })

CHOOSE = ["--menu", "54,175", "--key", "down"]
MENU = {
    "menu undo": ([*CHOOSE, "--key", "enter"], '""', 0, 0),
    "menu select all": ([*CHOOSE, "--key", "up", "--key", "enter"], '"hello world"', 0, 11),
    "menu delete": (["--key", "shift-home", *CHOOSE, *["--key", "down"] * 4, "--key", "enter"], '""', 0, 0),
    "menu copy and paste": (["--key", "shift-home", *CHOOSE, *["--key", "down"] * 2, "--key", "enter", "--key", "end", *CHOOSE,
                             "--key", "down", "--key", "enter"], '"hellohello world world"', 16, 16),
    "menu escape": ([*CHOOSE, "--key", "escape", "--key", "end"], '"hello world"', 11, 11),
    "menu click": (["--menu", "54,175", "--click", "100,367"], '"hello world"', 0, 11),
    "menu click outside": (["--menu", "54,175", "--click", "350,500", "--commit", "!"], '"hello! world"', 6, 6),
}


def help_arguments(program, folder, work):
    prefix = [program, folder / "demo/input.loom", "--verbose", "--size", "420x560", "--scale", "1", "--click", "200,133"]
    usage = "usage: LoomDesktop"
    failed = False

    def run(args, image):
        result = subprocess.run(args + ["--shot", image], capture_output=True, encoding="utf-8", errors="replace", timeout=120)
        fields = [match for line in result.stderr.splitlines() if (match := FIELD.search(line))]
        return result, fields

    for option in ("type", "commit"):
        image = work / f"help-value-{option}.png"
        result, fields = run([*prefix, f"--{option}", "--help"], image)
        ok = (result.returncode == 0 and usage not in result.stdout and fields and fields[-1][2] == '"--help"'
              and image.is_file() and image.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"))
        failed |= not ok
        print("same" if ok else "DIFFERENT", f"literal --help for --{option}")

    for name, args in (
        ("standalone", [program, "--help"]),
        ("after screen", [program, folder / "demo/input.loom", "--verbose", "--help"]),
        ("after value", [program, "--type", "--type", "--help"]),
    ):
        image = work / f"help-flag-{name}.png"
        result, _ = run(args, image)
        ok = result.returncode == 0 and usage in result.stdout and not image.exists()
        failed |= not ok
        print("same" if ok else "DIFFERENT", f"help flag {name}")

    image = work / "help-unknown.png"
    result, _ = run([*prefix, "--type", "--help", "--unknown", "value"], image)
    ok = result.returncode == 1 and "unknown option --unknown" in result.stderr and not image.exists()
    print("same" if ok else "DIFFERENT", "unknown flag after literal --help")
    return failed or not ok


def blur_and_secure(fields):
    if not fields:
        return False
    first = fields[0][1]
    initial = next(match for match in reversed(fields) if match[1] == first)
    final = fields[-1]
    return initial[2] == '"かな"' and final[1] != first and final.group(2, 4) == ("secure", "2")


def replay(app):
    failed = False
    folder = pathlib.Path(app)
    program = next(p for p in (folder / "LoomDesktop.exe", folder / "LoomDesktop") if p.exists())
    undo = "cmd-z" if sys.platform == "darwin" else "ctrl-z"
    with tempfile.TemporaryDirectory() as work:
        failed |= help_arguments(program, folder, pathlib.Path(work))
        trace, image = pathlib.Path(work, "trace.log"), pathlib.Path(work, "shot.png")

        def draw(steps, scale, document=folder / "demo/input.loom"):
            command = [program, document, "--verbose", "--size", "420x560", "--scale", str(scale), *steps, "--shot", image]
            done = subprocess.run(command, stderr=subprocess.PIPE, timeout=120, check=True)
            trace.write_bytes(done.stderr)
            return [match for match in map(FIELD.search, lines(trace)) if match]

        for name, (steps, text, start, end, depth) in REPLAYS.items():
            last = draw(["--click", "200,133", *[undo if step == "UNDO" else step for step in steps]], 1)[-1]
            found = (last[2], int(last[3]), int(last[4]), int(last[6]))
            failed |= found != (text, start, end, depth)
            print("same" if found == (text, start, end, depth) else "DIFFERENT", name, *found)
        steps = ["tab", "ab", "shift-enter", "ab", "shift-enter", "ab", "up", "1", "home", "2", "end", "3", "up", "4", "home", "down", "5", "shift-end", "6"]
        keys = {"tab", "shift-enter", "up", "down", "home", "end", "shift-end"}
        found = draw(["--click", "200,133", *[part for step in steps for part in ("--key" if step in keys else "--type", step)]], 1)[-1][2]
        moved = found == r'"ab4\n56\nab"'
        failed |= not moved
        print("same" if moved else "DIFFERENT", "multiline caret keys", found)
        rows = [step for number in "2345678" for step in ("--key", "shift-enter", "--type", number)]
        found = draw(["--click", "200,133", "--key", "tab", "--type", "1", *rows, "--key", "up", "--key", "home", "--type", "!"], 1)[-1][2]
        moved = found == r'"1\n2\n3\n4\n5\n6\n!7\n8"'
        failed |= not moved
        print("same" if moved else "DIFFERENT", "caret keys past the line limit", found)
        last = draw(["--click", "200,133", "--preedit", "かな", "--key", "tab", "--key", "tab", "--preedit", "か", "--commit", "ab"], 1)
        blurred = blur_and_secure(last)
        if not blurred:
            print("expected かな in the first field and secure caret 2 in a different field;",
                  "found", [match.group(1, 2, 4) for match in last], file=sys.stderr)
        failed |= not blurred
        print("same" if blurred else "DIFFERENT", "blur and secure field")
        form = pathlib.Path(work, "form.loom")
        form.write_text('''state word = "ab"
state digits = "12"
VStack(spacing: 0) {
    TextField(text: $word).limit(3).fillWidth().frame(height: 64)
    TextField(text: $digits).allow("[0-9]").fillWidth()
    TextField("Other")
    Spacer()
}
''', encoding="utf-8")
        steps = ["--click", "200,32", "--key", "end", "--preedit", "zhong", "--key", "tab",
                 "--preedit", "3", "--key", "shift-tab", "--key", "tab"]
        fields = draw(steps, 1, form)
        marked = [m.group(2, 5) for m in fields if m[5] != "none"]
        saved = (('"abzhong"', "2..7") in marked and ('"3"', "0..1") in marked
                 and any(m.group(2, 3, 4, 5) == ('"abz"', "0", "3", "none") for m in fields)
                 and fields[-1].group(2, 3, 4, 5) == ('"3"', "0", "1", "none"))
        failed |= not saved
        print("same" if saved else "DIFFERENT", "Tab and Shift-Tab during preedit", [m.group(2, 3, 4, 5) for m in fields])
        start = ["--click", "200,133"]
        place = ["--commit", "e\u0301W", "--key", "left"]
        cold = draw(start + place, 1)[-1]
        warm = draw(start + ["--commit", "\u00e9W", "--key", "backspace", "--key", "backspace", *place], 1)[-1]
        same = cold.group(2, 3, 4, 7) == warm.group(2, 3, 4, 7)
        failed |= not same
        print("same" if same else "DIFFERENT", "caret after retyping equivalent text")
        note = ["--click", "200,175", "--commit"]
        start = "cmd-up" if sys.platform == "darwin" else "ctrl-home"
        for name, (text, keys, anchor, caret_at) in LINES.items():
            last = draw([*note, text, *(v for key in keys for v in ("--key", start if key == "START" else key))], 1)[-1]
            found = int(last[3]), int(last[4])
            failed |= found != (anchor, caret_at)
            print("same" if found == (anchor, caret_at) else "DIFFERENT", name, *found)
        wrapped = draw([*note, "word " * 40, "--key", "up", "--key", "home", "--key", "end"], 1)
        last, up, home, end = [(int(match[4]), float(match[8])) for match in wrapped][-4:]
        kept = last[0] == 200 and up[1] == end[1] == home[1] < last[1] and 0 < home[0] < up[0] <= end[0] < 200
        failed |= not kept
        print("same" if kept else "DIFFERENT", "wrapped line", last, up, home, end)
        menu_field = ["--click", "200,175", "--commit", "hello world"]
        fifth_character = draw([*menu_field, "--key", "home", *(["--key", "right"] * 5)], 1)[-1]
        menu_point = f"{fifth_character[7]},{float(fifth_character[8]) + float(fifth_character[10]) / 2}"
        for name, (steps, text, anchor, caret_at) in MENU.items():
            if name in ("menu copy and paste", "menu click outside"):
                steps = [menu_point if step == "54,175" else step for step in steps]
            last = draw([*menu_field, *steps], 1)[-1]
            found = last[2], int(last[3]), int(last[4])
            failed |= found != (text, anchor, caret_at)
            print("same" if found == (text, anchor, caret_at) else "DIFFERENT", name, *found)
        composer = pathlib.Path(work, "composer.loom")
        composer.write_text('state note = ""\nVStack { TextField(text: $note).lineLimit(5).onTap { note = "" } }\n', encoding="utf-8")
        steps = ["--key", "tab", "--type", "a", "--key", "shift-enter", "--type", "b", "--key", "alt-enter", "--type", "c", "--key", "enter", "--type", "d"]
        typed = [match[2] for match in draw(steps, 1, composer)]
        sent = r'"a\nb\nc"' in typed and typed[-1] == '"d"'
        failed |= not sent
        print("same" if sent else "DIFFERENT", "new line and send", typed[-1])
        for scale in (1, 1.25, 1.5, 2):
            for keys in ([], ["up"] * 11, ["up"] * 11 + ["down"] * 7):
                draw([*note, "\n".join(["abcd"] * 12), *(v for key in keys for v in ("--key", key))], scale)
                failed |= caret(trace, image, scale)
            for steps in (["--click", "200,133", "--wait", "0.25", "--commit", "東京", "--preedit", "にほん@1,1"],
                          ["--click", "200,175", "--commit", "one", "--key", "enter", "--preedit", "に"]):
                draw(steps, scale)
                failed |= caret(trace, image, scale)
    return failed


def lines(path):
    with open(path, encoding="utf-8", errors="replace") as file:
        return [line.rstrip("\r\n") for line in file]


def steps(path):
    found, checkpoints, marks, name = {}, [], {}, "start"
    for line in lines(path):
        if match := STEP.search(line):
            name = match[1]
            checkpoints.append(name)
        elif match := FIELD.search(line):
            marks[name] = match[5]
            if match[5] == "none":
                state = match.group(1, 2, 3, 4, 6)
                kept = found.setdefault(name, [])
                if not kept or kept[-1] != state:
                    kept.append(state)
    return found, checkpoints, marks


def scenario_steps():
    return [line.split()[1] for line in lines(pathlib.Path(__file__).with_name("scenario.txt"))
            if line.startswith("step ")]


def compare(first, second, expected=None):
    a, left_steps, left_marks = steps(first)
    b, right_steps, right_marks = steps(second)
    failed = False
    for path, states, checkpoints, marks in ((first, a, left_steps, left_marks), (second, b, right_steps, right_marks)):
        if not states:
            print(f"{path}: no field states without marked text", file=sys.stderr)
            failed = True
        if expected is not None and checkpoints != expected:
            print(f"{path}: expected steps {', '.join(expected)}; found {', '.join(checkpoints) or 'none'}", file=sys.stderr)
            failed = True
        elif expected:
            missing = [name for name in expected if name not in marks]
            if missing:
                print(f"{path}: no field state at steps {', '.join(missing)}", file=sys.stderr)
                failed = True
            if marks.get(expected[-1]) != "none":
                print(f"{path}: no final field state without marked text at step {expected[-1]}", file=sys.stderr)
                failed = True
    for name in dict.fromkeys([*a, *b]):
        left, right = a.get(name, [None])[-1], b.get(name, [None])[-1]
        failed |= left != right
        print("same" if left == right else "DIFFERENT", name, left, "" if left == right else right)
    return failed


def pixels(path):
    with open(path, "rb") as file:
        data = file.read()
    at, packed = 8, b""
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        if kind == b"IHDR":
            width, height, depth, color, _, _, interlaced = struct.unpack(">IIBBBBB", body)
            if depth != 8 or color not in (2, 6) or interlaced:
                raise SystemExit(f"{path}: unsupported PNG")
        elif kind == b"IDAT":
            packed += body
        at += size + 12
    step = 4 if color == 6 else 3
    raw, stride, above, rows = zlib.decompress(packed), width * step, bytearray(width * step), []
    for y in range(height):
        start = y * (stride + 1)
        kind, row = raw[start], bytearray(raw[start + 1:start + 1 + stride])
        for i in range(stride):
            left, up, corner = row[i - step] if i >= step else 0, above[i], above[i - step] if i >= step else 0
            if kind == 1:
                row[i] = (row[i] + left) & 255
            elif kind == 2:
                row[i] = (row[i] + up) & 255
            elif kind == 3:
                row[i] = (row[i] + (left + up) // 2) & 255
            elif kind == 4:
                guess = left + up - corner
                near = min((abs(guess - left), 0, left), (abs(guess - up), 1, up), (abs(guess - corner), 2, corner))
                row[i] = (row[i] + near[2]) & 255
        rows.append(row)
        above = row
    return rows, step


def painted(path, scale, near):
    rows, step = pixels(path)
    x, y, w, h = near
    top, bottom = max(0, int((y - 12) * scale)), min(len(rows), int((y + h + 12) * scale))
    best = {}
    for column in range(max(0, int((x - 24) * scale)), min(len(rows[0]) // step, int((x + 24) * scale))):
        blue = [row for row in range(top, bottom) if rows[row][column * step + 2] - rows[row][column * step] > 24]
        if len(blue) >= h * scale * 0.8:
            best[column] = blue
    if not best:
        raise SystemExit(f"{path}: no painted caret")
    blue = min(best.values(), key=min)
    return min(best) / scale, min(blue) / scale, (max(best) + 1) / scale, (max(blue) + 1) / scale


def caret(trace, image, scale, step=None):
    field, native, found = None, None, step in (None, "start")
    for line in lines(trace):
        if match := STEP.search(line):
            if found and step is not None:
                break
            found = step is None or match[1] == step
        elif not found:
            continue
        elif match := FIELD.search(line):
            field = tuple(float(match[i]) for i in range(7, 11))
        elif match := WAYLAND.search(line):
            native = tuple(float(v) for v in match.groups())
        elif match := WINDOWS.search(line):
            left, top, right, bottom = (float(v) / scale for v in match.groups())
            native = (left, top, right - left, bottom - top)
    if not found or field is None:
        print(f"{trace}: no field at requested step {step or 'end of trace'}", file=sys.stderr)
        return True

    x, y, w, h = native or field
    left, top, right, bottom = painted(image, scale, field)
    errors = [abs(x - left), abs(y - top), abs(y + h - bottom)]
    print(f"painted {left:.2f} {top:.2f}..{bottom:.2f} {'native' if native else 'host'} {x:.2f} {y:.2f}..{y + h:.2f} error {max(errors):.2f}")
    return max(errors) > 1


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    command, *rest = sys.argv[1:] or [""]
    if command == "replay" and len(rest) == 1:
        sys.exit(replay(*rest))
    if command == "compare" and len(rest) == 2:
        sys.exit(compare(*rest, expected=scenario_steps()))
    if command == "compare" and len(rest) == 3 and rest[0] == "--partial":
        sys.exit(compare(*rest[1:]))
    if command == "caret" and len(rest) in (3, 4):
        sys.exit(caret(rest[0], rest[1], float(rest[2]), *rest[3:]))
    sys.exit("usage: check.py replay LoomDesktop-folder | compare [--partial] first.log second.log | caret trace.log image.png scale [step]")
