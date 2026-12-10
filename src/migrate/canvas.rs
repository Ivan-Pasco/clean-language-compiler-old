//! Rewrites for the canvas library's switch to actor scenes (Phase 5 slice
//! 5.9, foundation/convergence/decisions/04-libraries.md 4.4 and the CNV-*
//! recommendations of gaps/lib-canvas.md).
//!
//! frame.canvas expands `canvasScene:` itself, so these rules work on the
//! text of each scene block:
//!
//! - a scene written the old way — one scene-wide `draw:`, `onFrame:` and
//!   input / lifecycle handlers — becomes an actor class `Stage` (`can
//!   CanvasDraw`) whose methods are those blocks (`param="x,y"` names the
//!   parameters), placed by a `scene:` block; `on layer "x":` blocks at the
//!   top of `draw:` become one more actor each, placed on that layer;
//!   `state:` moves first and the declarations follow the new order;
//! - `background=` becomes the colour of the bare `canvas.clear` lines;
//! - drawing commands: `canvas.image src="a" opacity=` → `canvas.image "a"
//!   alpha=`, `canvas.scale x= y=` → `scaleX= scaleY=`, `r=` → `radius=`,
//!   `radiusX=`/`radiusY=` → `rx=`/`ry=`, `filled=false` → an outline
//!   (`stroke=1 strokeColor=`), the old size defaults written out,
//!   `canvas.blendMode` → `canvas.blend`, `canvas.clip` with its shape word,
//!   `canvas.sprite "a" sheet="b"` → `canvas.sprite "b"`, the old text
//!   baseline and tint strength written out;
//! - easing names → the family-first names (`easeOutCubic` → `cubicOut`,
//!   `ease.inQuad(t)` → `ease.quadIn(t)`); `audio.masterVolume value=` →
//!   `audio.setMasterVolume volume=`; scene transitions `fade` / `instant`
//!   → `fadeOut` / `none` with the old 0.5 s duration written out; the old
//!   camera.shake defaults written out; follow-camera `smoothing` turned
//!   from the share kept into the share covered;
//! - `path` blocks: quadratic `curveTo cx= cy=` → `quadTo cpX= cpY=`,
//!   `closePath` → `closed = true`, `arcTo` angles from radians to degrees;
//!   tweens: `orient = true` → `orient = <angle variable>`; timelines:
//!   `tween "a"` steps → `play tween "a"`; animState `"a" -> "b"` →
//!   `"a" to "b"`; particle ramps `a -> b` → `a to b`; animSprite defaults
//!   written out.
//!
//! What has no mechanical rewrite is a to-do with its line: `on layer`
//! nested inside `draw:`, input polling (`input.*`), `deltaTime()` outside
//! `onFrame:`, `time()`, `fps()`, `camera.setPosition` / `setZoom`, the
//! immediate path API, one-line effect setters, a `crossfade` transition,
//! `background=` without a bare `canvas.clear` to give it to.

use super::engine::{Change, Todo};
use super::server::code_mask;

/// Rule id, as listed in `rules::RULES`.
pub const CANVAS: &str = "canvas-scene";

/// The result of the canvas rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// One line of the scene being rebuilt: text and original line number.
#[derive(Clone)]
struct Line {
    text: String,
    at: usize,
}

/// A top-level section of a scene body: its header line and child lines.
struct Section {
    /// Comment lines at the section's level written just before it.
    lead: Vec<Line>,
    head: Line,
    body: Vec<Line>,
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(['\t', ' ']).len()
}

fn is_blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// Whether the file uses the canvas library.
pub fn uses_canvas(source: &str) -> bool {
    source
        .lines()
        .any(|l| !l.starts_with(['\t', ' ']) && l.starts_with("canvasScene:"))
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Byte offset of attribute `key=` (not `key==`) in the code of `line`,
/// at the start of an attribute.
fn attr_at(line: &str, key: &str) -> Option<usize> {
    let mask = code_mask(line);
    let pat = format!("{key}=");
    let mut from = 0;
    while let Some(rel) = line[from..].find(&pat) {
        let at = from + rel;
        from = at + 1;
        if !mask[at] {
            continue;
        }
        let starts = at == 0 || matches!(line.as_bytes()[at - 1], b' ' | b'\t');
        let after = at + pat.len();
        let compare = line.as_bytes().get(after) == Some(&b'=');
        if starts && !compare {
            return Some(at);
        }
    }
    None
}

/// End of the value of the attribute whose value starts at `vs`: the next
/// ` name=` outside string literals, a trailing `:` of a block header, or
/// the end of the line.
fn value_end(line: &str, vs: usize) -> usize {
    let bytes = line.as_bytes();
    let mut i = vs;
    while i < bytes.len() {
        let c = bytes[i];
        if c == b'"' {
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            i += 1;
            continue;
        }
        if c == b' ' {
            let rest = &line[i + 1..];
            let name_len = rest.bytes().take_while(|b| is_name_byte(*b)).count();
            // `name=` or, on a header line, `name = `.
            let after = rest[name_len..].trim_start_matches(' ');
            let eq_at = name_len + (rest.len() - name_len - after.len());
            if name_len > 0
                && rest.as_bytes().get(eq_at) == Some(&b'=')
                && rest.as_bytes().get(eq_at + 1) != Some(&b'=')
            {
                return i;
            }
            if line[i..].trim() == ":" {
                return i;
            }
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return line[..i].trim_end().len();
        }
        i += 1;
    }
    let t = line[..bytes.len()].trim_end();
    if t.ends_with(':') && t.len() > vs {
        return t.len() - 1;
    }
    t.len()
}

/// Value text of attribute `key` in `line`.
fn attr(line: &str, key: &str) -> Option<String> {
    let at = attr_at(line, key)?;
    let vs = at + key.len() + 1;
    Some(line[vs..value_end(line, vs)].trim().to_string())
}

/// `line` with attribute `key` renamed to `new_key`.
fn rename_attr(line: &str, key: &str, new_key: &str) -> String {
    match attr_at(line, key) {
        Some(at) => format!("{}{}{}", &line[..at], new_key, &line[at + key.len()..]),
        None => line.to_string(),
    }
}

/// `line` without attribute `key` (and the blank before it).
fn remove_attr(line: &str, key: &str) -> String {
    let Some(at) = attr_at(line, key) else {
        return line.to_string();
    };
    let vs = at + key.len() + 1;
    let ve = value_end(line, vs);
    let start = line[..at].trim_end().len();
    format!("{}{}", &line[..start], &line[ve..])
}

/// `line` with ` text` added after the command's attributes (before a
/// trailing `:` or `//` comment).
fn append_attr(line: &str, text: &str) -> String {
    let mask = code_mask(line);
    let mut end = line.len();
    if let Some(c) = (0..line.len()).find(|&i| !mask[i] && line[i..].starts_with("//")) {
        end = line[..c].trim_end().len();
    }
    let head = line[..end].trim_end();
    if let Some(stripped) = head.strip_suffix(':') {
        format!("{} {}:{}", stripped.trim_end(), text, &line[end..])
    } else {
        format!("{} {}{}", head, text, &line[end..])
    }
}

/// The family-first name of an old easing name ("" for an unknown name).
pub fn new_ease_name(old: &str) -> String {
    let lower: String = old
        .chars()
        .filter(|c| *c != '_')
        .collect::<String>()
        .to_lowercase();
    if lower == "linear" {
        return "linear".to_string();
    }
    const FAMILIES: &[&str] = &[
        "quad", "cubic", "quart", "quint", "sine", "expo", "circ", "elastic", "bounce", "back",
    ];
    let family = FAMILIES.iter().find(|f| lower.contains(*f));
    let rest = match family {
        Some(f) => lower.replacen(f, "", 1),
        None => lower.clone(),
    };
    let rest = rest.strip_prefix("ease").unwrap_or(&rest).to_string();
    let suffix = match rest.as_str() {
        "in" => "In",
        "out" => "Out",
        "inout" => "InOut",
        _ => return String::new(),
    };
    match family {
        Some(f) => format!("{f}{suffix}"),
        None => format!("ease{suffix}"),
    }
}

/// Old easing names in `ease = "..."`, `ease="..."`, `falloff="..."` and
/// `ease.<name>(` of `line` renamed.
fn rename_eases(line: &str) -> String {
    let mut out = line.to_string();
    for key in ["ease", "falloff"] {
        if let Some(v) = attr(&out, key) {
            if let Some(name) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
                let new = new_ease_name(name);
                if !new.is_empty() && new != name {
                    out = out.replacen(&format!("{key}={v}"), &format!("{key}=\"{new}\""), 1);
                }
            }
        }
    }
    let t = out.trim_start();
    if t.starts_with("ease") && t.contains('=') && !t.starts_with("ease.") {
        let eq = out.find('=').unwrap();
        let v = out[eq + 1..].trim();
        if let Some(name) = v.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            let new = new_ease_name(name);
            if !new.is_empty() && new != name && out[..eq].trim() == "ease" {
                out = format!("{}= \"{}\"", &out[..eq], new);
            }
        }
    }
    // ease.<old>( → ease.<new>(
    let mask = code_mask(&out);
    let mut result = String::new();
    let mut i = 0;
    let bytes = out.as_bytes();
    while i < bytes.len() {
        if mask[i]
            && out[i..].starts_with("ease.")
            && (i == 0 || !(is_name_byte(bytes[i - 1]) || bytes[i - 1] == b'.'))
        {
            let name_len = out[i + 5..]
                .bytes()
                .take_while(|b| is_name_byte(*b))
                .count();
            let name = &out[i + 5..i + 5 + name_len];
            let new = new_ease_name(name);
            result.push_str("ease.");
            result.push_str(if new.is_empty() { name } else { &new });
            i += 5 + name_len;
            continue;
        }
        let ch = out[i..].chars().next().unwrap();
        result.push(ch);
        i += ch.len_utf8();
    }
    result
}

/// The context of a line: the section of the scene body it is in.
#[derive(Clone, Copy, PartialEq)]
enum Ctx {
    Code,
    Path,
    Tween,
    Timeline,
    AnimState,
    Particles,
    Camera,
    AnimSprite,
}

/// Line-level rewrites of one scene line. Returns the new line and pushes
/// to-dos.
fn rewrite_line(line: &str, at: usize, ctx: Ctx, todos: &mut Vec<Todo>) -> String {
    let t = line.trim();
    if t.starts_with("//") || t.is_empty() {
        return line.to_string();
    }
    let mut out = rename_eases(line);
    let todo = |todos: &mut Vec<Todo>, message: String| {
        todos.push(Todo {
            line: at,
            rule: CANVAS.to_string(),
            message,
        });
    };
    let mask = code_mask(&out);
    let code: String = out
        .char_indices()
        .map(|(i, c)| {
            if mask.get(i).copied().unwrap_or(false) {
                c
            } else {
                ' '
            }
        })
        .collect();
    for word in ["input.", "time()", "fps()"] {
        if let Some(p) = code.find(word) {
            if p == 0 || !(is_name_byte(code.as_bytes()[p - 1]) || code.as_bytes()[p - 1] == b'.') {
                todo(
                    todos,
                    format!(
                        "`{word}` was removed: input comes through the actor hooks (onPointerDown(number x, number y), onKeyDown(string key), ...) and the frame time through onFrame(number dt) (gap CNV-49)"
                    ),
                );
            }
        }
    }
    match ctx {
        Ctx::Path => {
            let op = t.split([' ', '=']).next().unwrap_or("");
            if op == "closePath" {
                out = out.replacen("closePath", "closed = true", 1);
            } else if op == "curveTo" && attr(&out, "cp1x").is_none() {
                out = out.replacen("curveTo", "quadTo", 1);
                out = rename_attr(&out, "cx", "cpX");
                out = rename_attr(&out, "cy", "cpY");
            } else if op == "arcTo" {
                for (key, dflt) in [("startAngle", None), ("endAngle", Some("360"))] {
                    match attr(&out, key) {
                        Some(v) => {
                            let deg = match v.parse::<f64>() {
                                Ok(r) => format_number(r.to_degrees()),
                                Err(_) => format!("({v}) * 57.29577951308232"),
                            };
                            out = out.replacen(&format!("{key}={v}"), &format!("{key}={deg}"), 1);
                        }
                        None => {
                            if let Some(d) = dflt {
                                out = append_attr(&out, &format!("{key}={d}"));
                            }
                        }
                    }
                }
            }
        }
        Ctx::Timeline => {
            if t.starts_with("tween \"") && !t.ends_with(':') {
                out = out.replacen("tween \"", "play tween \"", 1);
            }
        }
        Ctx::AnimState => {
            if t.starts_with('"') && t.contains("->") {
                out = out.replacen(" -> ", " to ", 1).replacen("->", " to ", 1);
            }
        }
        Ctx::Particles => {
            let key = t.split([' ', '=']).next().unwrap_or("");
            if matches!(key, "size" | "alpha" | "speed" | "color") && t.contains('=') {
                if let Some(eq) = out.find('=') {
                    let v = out[eq + 1..].trim().to_string();
                    let new = if v.contains("->") {
                        let parts: Vec<&str> = v.splitn(2, "->").collect();
                        Some(format!("{} to {}", parts[0].trim(), parts[1].trim()))
                    } else if v.contains("..") && !v.starts_with('[') {
                        let parts: Vec<&str> = v.splitn(2, "..").collect();
                        Some(format!("{} to {}", parts[0].trim(), parts[1].trim()))
                    } else {
                        None
                    };
                    if let Some(n) = new {
                        out = format!("{} = {}", out[..eq].trim_end_matches(' '), n);
                    }
                }
            }
        }
        _ => {}
    }
    if ctx != Ctx::Code {
        return out;
    }
    let tt = out.trim_start().to_string();
    let lead = &out[..out.len() - tt.len()];
    if let Some(cmd_line) = tt.strip_prefix("canvas.") {
        let cmd: String = cmd_line
            .bytes()
            .take_while(|b| is_name_byte(*b))
            .map(char::from)
            .collect();
        let block = tt.trim_end().ends_with(':');
        let mut l = tt.clone();
        match cmd.as_str() {
            "image" => {
                if let Some(src) = attr(&l, "src") {
                    if src.starts_with('"') {
                        l = remove_attr(&l, "src");
                        l = l.replacen("canvas.image", &format!("canvas.image {src}"), 1);
                    } else {
                        todo(todos, "`canvas.image src=` with a value that is not a literal: write the image asset's name first, canvas.image \"name\" x= y= (gap CNV-20)".to_string());
                    }
                }
                l = rename_attr(&l, "opacity", "alpha");
            }
            "scale" => {
                l = rename_attr(&l, "x", "scaleX");
                l = rename_attr(&l, "y", "scaleY");
            }
            "circle" => {
                l = rename_attr(&l, "r", "radius");
                if attr(&l, "radius").is_none() {
                    l = append_attr(&l, "radius=10");
                }
            }
            "rect" => {
                if attr(&l, "width").is_none() {
                    l = append_attr(&l, "width=100");
                }
                if attr(&l, "height").is_none() {
                    l = append_attr(&l, "height=100");
                }
            }
            "ellipse" => {
                l = rename_attr(&l, "radiusX", "rx");
                l = rename_attr(&l, "radiusY", "ry");
                if attr(&l, "rx").is_none() {
                    l = append_attr(&l, "rx=50");
                }
                if attr(&l, "ry").is_none() {
                    l = append_attr(&l, "ry=25");
                }
            }
            "text" => {
                if attr(&l, "baseline").is_none() {
                    l = append_attr(&l, "baseline=\"alphabetic\"");
                }
                if let Some(a) = attr(&l, "align") {
                    let new = match a.as_str() {
                        "\"start\"" => Some("\"left\""),
                        "\"end\"" => Some("\"right\""),
                        _ => None,
                    };
                    if let Some(n) = new {
                        l = l.replacen(&format!("align={a}"), &format!("align={n}"), 1);
                    }
                }
            }
            "sprite" => {
                if attr(&l, "state").is_none() {
                    if let Some(sheet) = attr(&l, "sheet") {
                        if let (Some(q1), true) = (l.find('"'), sheet.starts_with('"')) {
                            if let Some(q2) = l[q1 + 1..].find('"') {
                                let first = l[q1..q1 + q2 + 2].to_string();
                                l = remove_attr(&l, "sheet");
                                l = l.replacen(&first, &sheet, 1);
                            }
                        }
                    }
                }
                if attr(&l, "tint").is_some() && attr(&l, "tintStrength").is_none() {
                    l = append_attr(&l, "tintStrength=0.5");
                }
            }
            "blendMode" => {
                if block {
                    l = l.replacen("canvas.blendMode", "canvas.blend", 1);
                    l = l.replace("mode=\"source-over\"", "mode=\"normal\"");
                } else {
                    todo(todos, "a one-line `canvas.blendMode` set the mode until changed: wrap the commands it applies to in `canvas.blend mode=...:` (gap CNV-23)".to_string());
                }
            }
            "alpha" | "shadow" if !block => {
                todo(todos, format!("a one-line `canvas.{cmd}` set the effect until changed: wrap the commands it applies to in `canvas.{cmd} ...:` (an effect is a block)"));
            }
            "clip" if block => {
                let rest = l["canvas.clip".len()..].trim_start();
                if !(rest.starts_with("rect ")
                    || rest.starts_with("circle ")
                    || rest.starts_with("path "))
                {
                    if let Some(p) = attr(&l, "path") {
                        l = remove_attr(&l, "path");
                        l = l.replacen("canvas.clip", &format!("canvas.clip path {p}"), 1);
                    } else if attr(&l, "radius").is_some() {
                        l = l.replacen("canvas.clip", "canvas.clip circle", 1);
                    } else {
                        l = l.replacen("canvas.clip", "canvas.clip rect", 1);
                    }
                }
            }
            "beginPath" | "moveTo" | "lineTo" | "curveTo" | "cubicTo" | "arc" | "closePath"
            | "fill" | "stroke" => {
                todo(todos, format!("`canvas.{cmd}` (the immediate path API) was removed: declare the shape as a scene-level `path \"name\":` block and draw it with canvas.drawPath \"name\" (gap CNV-26)"));
            }
            _ => {}
        }
        if matches!(cmd.as_str(), "circle" | "rect" | "triangle" | "ellipse")
            && attr(&l, "filled").as_deref() == Some("false")
        {
            l = remove_attr(&l, "filled");
            match attr(&l, "color") {
                Some(c) => {
                    l = remove_attr(&l, "color");
                    l = append_attr(&l, &format!("stroke=1 strokeColor={c}"));
                }
                None => l = append_attr(&l, "stroke=1"),
            }
        } else if attr(&l, "filled").as_deref() == Some("true") {
            l = remove_attr(&l, "filled");
        }
        out = format!("{lead}{l}");
    } else if tt.starts_with("audio.masterVolume") {
        out = format!(
            "{lead}{}",
            rename_attr(
                &tt.replacen("audio.masterVolume", "audio.setMasterVolume", 1),
                "value",
                "volume"
            )
        );
    } else if tt.starts_with("scene.changeTo ") {
        let mut l = tt.clone();
        match attr(&l, "transition").as_deref() {
            Some("\"fade\"") => l = l.replacen("transition=\"fade\"", "transition=\"fadeOut\"", 1),
            Some("\"instant\"") => l = l.replacen("transition=\"instant\"", "transition=\"none\"", 1),
            Some("\"crossfade\"") => todo(todos, "the `crossfade` scene transition was removed: use \"fadeOut\" or a slide (gap CNV-11)".to_string()),
            _ => {}
        }
        if attr(&l, "transition").is_some() && attr(&l, "duration").is_none() {
            l = append_attr(&l, "duration=0.5");
        }
        out = format!("{lead}{l}");
    } else if tt.starts_with("camera.shake") {
        let mut l = tt.clone();
        if attr(&l, "intensity").is_none() {
            l = append_attr(&l, "intensity=5");
        }
        if attr(&l, "duration").is_none() {
            l = append_attr(&l, "duration=0.3");
        }
        if attr(&l, "falloff").is_none() {
            l = append_attr(&l, "falloff=\"easeOut\"");
        }
        out = format!("{lead}{l}");
    } else if tt.starts_with("camera.setPosition") || tt.starts_with("camera.setZoom") {
        todo(todos, "`camera.setPosition` / `camera.setZoom` were removed: give camera: x = / y = / zoom = variables and change them (gap CNV-46)".to_string());
    } else if tt.starts_with("on layer ") {
        todo(todos, "`on layer` inside drawing code: an actor is put on a layer in scene: — move this block into its own actor class placed under `on layer` in scene:".to_string());
    }
    out
}

/// A number written without a trailing `.0` noise (`90`, `45.5`).
fn format_number(v: f64) -> String {
    let r = (v * 1e9).round() / 1e9;
    if (r - r.round()).abs() < 1e-9 {
        format!("{}", r.round() as i64)
    } else {
        format!("{r}")
    }
}

/// `"x,y"` of `param="x,y"` on a handler header, or the defaults.
fn handler_params(head: &str, defaults: &[&str]) -> Vec<String> {
    let given = attr(head.trim_end_matches(':'), "param").and_then(|v| {
        v.strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .map(str::to_string)
    });
    let mut out: Vec<String> = defaults.iter().map(|s| s.to_string()).collect();
    if let Some(g) = given {
        for (i, p) in g.split(',').enumerate() {
            if i < out.len() && !p.trim().is_empty() {
                out[i] = p.trim().to_string();
            }
        }
    }
    out
}

/// A class name for a layer: `hud` → `HudLayer`, `bg-stars` → `BgStarsLayer`.
fn layer_class(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            if upper {
                out.push(c.to_ascii_uppercase());
            } else {
                out.push(c);
            }
            upper = false;
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.as_bytes()[0].is_ascii_digit() {
        out.insert_str(0, "Layer");
    }
    out.push_str("Layer");
    out
}

/// The sections of a scene body (lines after the header).
fn sections(lines: &[Line], base: usize) -> (Vec<Section>, Vec<Line>) {
    let mut out: Vec<Section> = Vec::new();
    let mut stray = Vec::new();
    let mut pending: Vec<Line> = Vec::new();
    for l in lines {
        if !is_blank(&l.text) && indent_of(&l.text) == base && l.text.trim().starts_with("//") {
            pending.push(l.clone());
        } else if !is_blank(&l.text) && indent_of(&l.text) == base {
            out.push(Section {
                lead: std::mem::take(&mut pending),
                head: l.clone(),
                body: Vec::new(),
            });
        } else if !pending.is_empty() && is_blank(&l.text) {
            pending.push(l.clone());
        } else if let Some(s) = out.last_mut() {
            s.body.push(l.clone());
        } else if !is_blank(&l.text) {
            stray.push(l.clone());
        }
    }
    if let Some(s) = out.last_mut() {
        s.body.extend(pending);
    }
    (out, stray)
}

fn section_key(head: &str) -> String {
    let t = head.trim();
    let word: String = t
        .bytes()
        .take_while(|b| is_name_byte(*b))
        .map(char::from)
        .collect();
    word
}

/// Re-indent `body` so its first level sits at `indent`.
fn reindent(body: &[Line], indent: &str) -> Vec<Line> {
    let child = body
        .iter()
        .filter(|l| !is_blank(&l.text))
        .map(|l| indent_of(&l.text))
        .min()
        .unwrap_or(0);
    body.iter()
        .map(|l| {
            if is_blank(&l.text) {
                Line {
                    text: String::new(),
                    at: l.at,
                }
            } else {
                let extra = &l.text[child.min(indent_of(&l.text))..indent_of(&l.text)];
                Line {
                    text: format!("{indent}{extra}{}", l.text.trim_start()),
                    at: l.at,
                }
            }
        })
        .collect()
}

/// Trailing blank lines dropped.
fn trim_blank(mut body: Vec<Line>) -> Vec<Line> {
    while body.last().is_some_and(|l| is_blank(&l.text)) {
        body.pop();
    }
    while body.first().is_some_and(|l| is_blank(&l.text)) {
        body.remove(0);
    }
    body
}

/// Rebuild one old scene. `head` is the `canvasScene:` line, `body` its
/// lines. Returns the new lines.
fn convert_scene(
    head: &Line,
    body: &[Line],
    todos: &mut Vec<Todo>,
    changes: &mut Vec<Change>,
) -> Vec<Line> {
    let base = body
        .iter()
        .find(|l| !is_blank(&l.text))
        .map(|l| indent_of(&l.text))
        .unwrap_or(1);
    let unit: String = body
        .iter()
        .find(|l| !is_blank(&l.text))
        .map(|l| l.text[..indent_of(&l.text)].to_string())
        .unwrap_or_else(|| "\t".to_string());
    let one = if unit.starts_with('\t') {
        "\t".to_string()
    } else {
        unit.clone()
    };
    let ind = |n: usize| one.repeat(n);
    let (secs, stray) = sections(body, base);
    for s in &stray {
        todos.push(Todo {
            line: s.at,
            rule: CANVAS.to_string(),
            message: "a line before the first section of the scene".to_string(),
        });
    }
    let has_old = secs.iter().any(|s| {
        matches!(
            section_key(&s.head.text).as_str(),
            "draw"
                | "onFrame"
                | "onPointerDown"
                | "onPointerMove"
                | "onPointerUp"
                | "onKeyDown"
                | "onKeyUp"
                | "onExit"
                | "onPause"
                | "onResume"
        )
    });
    let has_new = secs
        .iter()
        .any(|s| s.head.text.trim() == "scene:" || s.head.text.trim().starts_with("class "));
    // A scene already in the actor form is left as written: its values
    // (follow `smoothing`, `arcTo` angles, text and tint defaults) already
    // have the new meaning, so converting them again would change it, and
    // its `scene:` block places actors (`on layer` there is not drawing).
    if has_new && !has_old {
        if attr(&head.text, "background").is_some() {
            todos.push(Todo {
                line: head.at,
                rule: CANVAS.to_string(),
                message:
                    "`background=` was removed: a Background actor draws canvas.clear color=..."
                        .to_string(),
            });
        }
        return std::iter::once(head.clone())
            .chain(body.iter().cloned())
            .collect();
    }

    // background= → the colour of the bare canvas.clear lines.
    let mut header = head.text.clone();
    let mut bg: Option<String> = None;
    if let Some(v) = attr(&header, "background") {
        header = remove_attr(&header, "background");
        bg = Some(v);
    }

    // Line-level rewrites per section.
    let ctx_of = |key: &str| match key {
        "path" => Ctx::Path,
        "tween" => Ctx::Tween,
        "timeline" => Ctx::Timeline,
        "animState" => Ctx::AnimState,
        "particles" => Ctx::Particles,
        "camera" => Ctx::Camera,
        "animSprite" => Ctx::AnimSprite,
        "assets" | "layers" | "state" | "customEase" | "gradient" => Ctx::Tween,
        _ => Ctx::Code,
    };
    let mut secs: Vec<Section> = secs
        .into_iter()
        .map(|s| {
            let key = section_key(&s.head.text);
            let ctx = ctx_of(&key);
            let head_text = if ctx == Ctx::Code {
                s.head.text.clone()
            } else {
                rewrite_line(&s.head.text, s.head.at, ctx, todos)
            };
            let in_class_or_code = key == "class" || ctx == Ctx::Code;
            // In a particles block only the overLifetime: lines are ramps;
            // `a..b` elsewhere is a range.
            let mut ramp_indent: Option<usize> = None;
            let body = s
                .body
                .iter()
                .map(|l| {
                    let mut line_ctx = if in_class_or_code { Ctx::Code } else { ctx };
                    if ctx == Ctx::Particles && !is_blank(&l.text) {
                        let ind = indent_of(&l.text);
                        if ramp_indent.is_some_and(|r| ind <= r) {
                            ramp_indent = None;
                        }
                        if l.text.trim() == "overLifetime:" {
                            ramp_indent = Some(ind);
                        }
                        if ramp_indent.is_none() || l.text.trim() == "overLifetime:" {
                            line_ctx = Ctx::Tween;
                        }
                    }
                    Line {
                        text: rewrite_line(&l.text, l.at, line_ctx, todos),
                        at: l.at,
                    }
                })
                .collect();
            Section {
                lead: s.lead,
                head: Line {
                    text: head_text,
                    at: s.head.at,
                },
                body,
            }
        })
        .collect();

    // tween: orient = true → orient = <angle variable>.
    for s in secs
        .iter_mut()
        .filter(|s| section_key(&s.head.text) == "tween")
    {
        let vars: Vec<String> = s
            .body
            .iter()
            .map(|l| l.text.trim().to_string())
            .filter(|t| !t.starts_with("//") && attr(t, "to").is_some())
            .map(|t| t.split([' ', '=']).next().unwrap_or("").to_string())
            .collect();
        for l in s.body.iter_mut() {
            let t = l.text.trim();
            if t.starts_with("orient") && t.ends_with("true") && t.contains('=') {
                let angle = match (vars.first(), vars.get(1)) {
                    (Some(x), Some(y)) if x == "x" && y == "y" => "angle".to_string(),
                    (Some(x), Some(y))
                        if x.ends_with('X') && *y == format!("{}Y", &x[..x.len() - 1]) =>
                    {
                        format!("{}Angle", &x[..x.len() - 1])
                    }
                    _ => String::new(),
                };
                if angle.is_empty() {
                    todos.push(Todo {
                        line: l.at,
                        rule: CANVAS.to_string(),
                        message:
                            "`orient = true` names the angle variable now: orient = <variable>"
                                .to_string(),
                    });
                } else {
                    let lead = l.text[..indent_of(&l.text)].to_string();
                    l.text = format!("{lead}orient = {angle}");
                }
            } else if t.starts_with("orient") && t.ends_with("false") {
                l.text = String::new();
            }
        }
    }
    // camera: smoothing is the share covered now; animSprite defaults.
    for s in secs.iter_mut() {
        let key = section_key(&s.head.text);
        if key == "camera" {
            let follows = s.body.iter().any(|l| {
                let t = l.text.trim();
                t.starts_with("followX") || t.starts_with("followY")
            });
            if follows {
                let mut found = false;
                for l in s.body.iter_mut() {
                    let t = l.text.trim().to_string();
                    if t.starts_with("smoothing") && t.contains('=') {
                        found = true;
                        let v = t[t.find('=').unwrap() + 1..].trim().to_string();
                        let new = match v.parse::<f64>() {
                            Ok(k) => format_number(1.0 - k),
                            Err(_) => format!("1.0 - ({v})"),
                        };
                        let lead = l.text[..indent_of(&l.text)].to_string();
                        l.text = format!("{lead}smoothing = {new}");
                    }
                }
                if !found {
                    let lead = s
                        .body
                        .iter()
                        .find(|l| !is_blank(&l.text))
                        .map(|l| l.text[..indent_of(&l.text)].to_string())
                        .unwrap_or_else(|| ind(base + 1));
                    let at = s.head.at;
                    let pos = s
                        .body
                        .iter()
                        .rposition(|l| !is_blank(&l.text))
                        .map(|p| p + 1)
                        .unwrap_or(0);
                    s.body.insert(
                        pos,
                        Line {
                            text: format!("{lead}smoothing = 0.92"),
                            at,
                        },
                    );
                }
            }
        } else if key == "animSprite" {
            let lead = s
                .body
                .iter()
                .find(|l| !is_blank(&l.text))
                .map(|l| l.text[..indent_of(&l.text)].to_string())
                .unwrap_or_else(|| ind(base + 1));
            let at = s.head.at;
            for (k, dflt) in [("frames", "0..0"), ("fps", "12"), ("loop", "true")] {
                let has = s.body.iter().any(|l| {
                    let t = l.text.trim();
                    t.starts_with(k) && t[k.len()..].trim_start().starts_with('=')
                });
                if !has {
                    let pos = s
                        .body
                        .iter()
                        .rposition(|l| !is_blank(&l.text))
                        .map(|p| p + 1)
                        .unwrap_or(0);
                    s.body.insert(
                        pos,
                        Line {
                            text: format!("{lead}{k} = {dflt}"),
                            at,
                        },
                    );
                }
            }
            if !s.body.iter().any(|l| l.text.trim().starts_with("sheet")) {
                todos.push(Todo {
                    line: s.head.at,
                    rule: CANVAS.to_string(),
                    message: "an animSprite names its spritesheet: sheet = \"name\" (gap CNV-25)"
                        .to_string(),
                });
            }
        }
    }

    if !has_old {
        // A scene with neither old blocks nor the actor form (declarations
        // only): its line-level forms are rewritten in place.
        let mut out = vec![Line {
            text: header,
            at: head.at,
        }];
        for s in secs {
            out.extend(s.lead);
            out.push(s.head);
            out.extend(s.body);
        }
        return out;
    }

    // --- the old scene-wide blocks become actor classes -------------------
    let mut stage_methods: Vec<Line> = Vec::new();
    let mut layer_actors: Vec<(String, String, Vec<Line>)> = Vec::new();
    let mut handled_bg = bg.is_none();
    let method_indent = ind(base + 3);
    let body_indent = ind(base + 4);
    let push_method =
        |sig: String, at: usize, lead: &[Line], body: Vec<Line>, stage_methods: &mut Vec<Line>| {
            if !stage_methods.is_empty() {
                stage_methods.push(Line {
                    text: String::new(),
                    at,
                });
            }
            let lead = trim_blank(lead.to_vec());
            stage_methods.extend(reindent(&lead, &method_indent));
            stage_methods.push(Line {
                text: format!("{method_indent}{sig}"),
                at,
            });
            let body = trim_blank(body);
            if body
                .iter()
                .all(|l| is_blank(&l.text) || l.text.trim().starts_with("//"))
            {
                stage_methods.extend(reindent(&body, &body_indent));
                stage_methods.push(Line {
                    text: format!("{body_indent}return"),
                    at,
                });
            } else {
                stage_methods.extend(reindent(&body, &body_indent));
            }
        };
    let mut kept: Vec<Section> = Vec::new();
    for s in secs {
        let key = section_key(&s.head.text);
        let at = s.head.at;
        let lead = s.lead.clone();
        match key.as_str() {
            "draw" => {
                // `on layer` blocks at the top of draw: → their own actors.
                let child_base = s
                    .body
                    .iter()
                    .find(|l| !is_blank(&l.text))
                    .map(|l| indent_of(&l.text))
                    .unwrap_or(base + 1);
                let mut rest: Vec<Line> = Vec::new();
                let mut i = 0;
                while i < s.body.len() {
                    let l = &s.body[i];
                    let t = l.text.trim();
                    if indent_of(&l.text) == child_base
                        && t.starts_with("on layer \"")
                        && t.ends_with(':')
                    {
                        // The to-do rewrite_line gave this line is resolved here.
                        todos.retain(|td| td.line != l.at || !td.message.starts_with("`on layer`"));
                        let name = t["on layer \"".len()..]
                            .split('"')
                            .next()
                            .unwrap_or("")
                            .to_string();
                        let mut block = Vec::new();
                        i += 1;
                        while i < s.body.len()
                            && (is_blank(&s.body[i].text)
                                || indent_of(&s.body[i].text) > child_base)
                        {
                            block.push(s.body[i].clone());
                            i += 1;
                        }
                        if let Some(existing) = layer_actors.iter_mut().find(|(n, _, _)| *n == name)
                        {
                            existing.2.extend(block);
                        } else {
                            layer_actors.push((name.clone(), layer_class(&name), block));
                        }
                        continue;
                    }
                    rest.push(l.clone());
                    i += 1;
                }
                if let Some(b) = &bg {
                    for l in rest.iter_mut() {
                        let t = l.text.trim();
                        if t == "canvas.clear" {
                            l.text = format!("{} color={b}", l.text.trim_end());
                            handled_bg = true;
                        } else if t.starts_with("canvas.clear ") {
                            // A clear with its own colour: background= only
                            // coloured the canvas before the first frame.
                            handled_bg = true;
                        }
                    }
                }
                push_method(
                    "void draw()".to_string(),
                    at,
                    &lead,
                    rest,
                    &mut stage_methods,
                );
            }
            "onFrame" => {
                let p = handler_params(&s.head.text, &["dt"]);
                let body: Vec<Line> = s
                    .body
                    .iter()
                    .map(|l| {
                        let mask = code_mask(&l.text);
                        let mut text = l.text.clone();
                        if let Some(at) = text.find("deltaTime()") {
                            if mask[at] {
                                text = text.replace("deltaTime()", &p[0]);
                                todos
                                    .retain(|td| td.line != l.at || !td.message.contains("time()"));
                            }
                        }
                        Line { text, at: l.at }
                    })
                    .collect();
                push_method(
                    format!("void onFrame(number {})", p[0]),
                    at,
                    &lead,
                    body,
                    &mut stage_methods,
                );
            }
            "onPointerDown" | "onPointerMove" | "onPointerUp" => {
                let p = handler_params(&s.head.text, &["px", "py"]);
                push_method(
                    format!("void {key}(number {}, number {})", p[0], p[1]),
                    at,
                    &lead,
                    s.body,
                    &mut stage_methods,
                );
            }
            "onKeyDown" | "onKeyUp" => {
                let p = handler_params(&s.head.text, &["key"]);
                push_method(
                    format!("void {key}(string {})", p[0]),
                    at,
                    &lead,
                    s.body,
                    &mut stage_methods,
                );
            }
            "onExit" | "onPause" | "onResume" => {
                push_method(
                    format!("void {key}()"),
                    at,
                    &lead,
                    s.body,
                    &mut stage_methods,
                );
            }
            _ => kept.push(s),
        }
    }
    if !stage_methods.iter().any(|l| l.text.trim() == "void draw()") {
        let at = head.at;
        let mut with_draw = vec![
            Line {
                text: format!("{method_indent}void draw()"),
                at,
            },
            Line {
                text: format!("{body_indent}return"),
                at,
            },
        ];
        if !stage_methods.is_empty() {
            with_draw.push(Line {
                text: String::new(),
                at,
            });
        }
        with_draw.extend(stage_methods);
        stage_methods = with_draw;
    }
    if !handled_bg {
        todos.push(Todo {
            line: head.at,
            rule: CANVAS.to_string(),
            message: "`background=` was removed and draw: has no bare `canvas.clear` to take its colour: draw the background in an actor (canvas.clear color=...)".to_string(),
        });
        header = head.text.clone();
    }

    // Names in use, so the generated classes do not clash.
    let used: Vec<String> = kept
        .iter()
        .flat_map(|s| std::iter::once(&s.head).chain(s.body.iter()))
        .map(|l| l.text.clone())
        .collect();
    let taken = |n: &str| {
        used.iter().any(|t| {
            t.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                .any(|w| w == n)
        })
    };
    let mut stage = "Stage".to_string();
    let mut k = 2;
    while taken(&stage) {
        stage = format!("Stage{k}");
        k += 1;
    }

    let order = |key: &str| -> usize {
        match key {
            "state" => 0,
            "class" => 1,
            "assets" => 2,
            "layers" => 3,
            "animSprite" => 4,
            "particles" => 5,
            "tween" => 6,
            "timeline" => 7,
            "animState" => 8,
            "path" => 9,
            "gradient" => 10,
            "customEase" => 11,
            "camera" => 12,
            "init" => 13,
            "scene" => 14,
            _ => 15,
        }
    };
    kept.sort_by_key(|s| order(&section_key(&s.head.text)));
    let mut out = vec![Line {
        text: header,
        at: head.at,
    }];
    let blank_after_header = body.first().is_some_and(|l| is_blank(&l.text));
    let mut emitted_classes = false;
    let emit_classes = |out: &mut Vec<Line>| {
        let at = head.at;
        let mut class_lines = Vec::new();
        if out.len() > 1 || blank_after_header {
            class_lines.push(Line {
                text: String::new(),
                at,
            });
        }
        class_lines.extend([
            Line {
                text: format!("{}class {stage} can CanvasDraw", ind(base)),
                at,
            },
            Line {
                text: format!("{}functions:", ind(base + 1)),
                at,
            },
            Line {
                text: format!("{}public:", ind(base + 2)),
                at,
            },
        ]);
        class_lines.extend(stage_methods.clone());
        for (_, cls, block) in &layer_actors {
            class_lines.push(Line {
                text: String::new(),
                at,
            });
            class_lines.push(Line {
                text: format!("{}class {cls} can CanvasDraw", ind(base)),
                at,
            });
            class_lines.push(Line {
                text: format!("{}functions:", ind(base + 1)),
                at,
            });
            class_lines.push(Line {
                text: format!("{}public:", ind(base + 2)),
                at,
            });
            class_lines.push(Line {
                text: format!("{}void draw()", ind(base + 3)),
                at,
            });
            let block = trim_blank(block.clone());
            class_lines.extend(reindent(&block, &ind(base + 4)));
        }
        out.extend(class_lines);
    };
    for s in kept {
        let key = section_key(&s.head.text);
        if !emitted_classes && order(&key) >= 2 {
            emit_classes(&mut out);
            emitted_classes = true;
        }
        if out.last().is_some_and(|l| !is_blank(&l.text)) && (out.len() > 1 || blank_after_header) {
            out.push(Line {
                text: String::new(),
                at: s.head.at,
            });
        }
        out.extend(trim_blank(s.lead));
        out.push(s.head);
        out.extend(trim_blank(s.body));
    }
    if !emitted_classes {
        emit_classes(&mut out);
    }
    let at = head.at;
    out.push(Line {
        text: String::new(),
        at,
    });
    out.push(Line {
        text: format!("{}scene:", ind(base)),
        at,
    });
    out.push(Line {
        text: format!("{}{stage}", ind(base + 1)),
        at,
    });
    for (name, cls, _) in &layer_actors {
        out.push(Line {
            text: format!("{}on layer \"{name}\":", ind(base + 1)),
            at,
        });
        out.push(Line {
            text: format!("{}{cls}", ind(base + 2)),
            at,
        });
    }
    changes.push(Change {
        line: head.at,
        rule: CANVAS,
        before: "canvasScene with a scene-wide draw: / onFrame: / handlers".to_string(),
        after: format!(
            "actor class {stage}{} placed by scene:",
            if layer_actors.is_empty() {
                String::new()
            } else {
                format!(
                    " and {}",
                    layer_actors
                        .iter()
                        .map(|(_, c, _)| c.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        ),
    });
    out
}

/// Apply the canvas rule to `source` (`only` limits the run to one rule).
pub fn rewrite(source: &str, _path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != CANVAS) || !uses_canvas(source) {
        return out;
    }
    let mut result: Vec<Line> = Vec::with_capacity(lines.len() + 16);
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        if !line.starts_with(['\t', ' ']) && line.starts_with("canvasScene:") {
            let head = Line {
                text: line.clone(),
                at: i + 1,
            };
            let mut body = Vec::new();
            let mut j = i + 1;
            while j < lines.len() && (is_blank(&lines[j]) || lines[j].starts_with(['\t', ' '])) {
                body.push(Line {
                    text: lines[j].clone(),
                    at: j + 1,
                });
                j += 1;
            }
            // Trailing blank lines stay after the block.
            let mut tail = Vec::new();
            while body.last().is_some_and(|l| is_blank(&l.text)) {
                tail.insert(0, body.pop().unwrap());
            }
            let before: Vec<String> = std::iter::once(head.text.clone())
                .chain(body.iter().map(|l| l.text.clone()))
                .collect();
            let converted = convert_scene(&head, &body, &mut out.todos, &mut out.changes);
            // Line-level changes report: every original line whose text changed.
            let after_texts: Vec<String> = converted.iter().map(|l| l.text.clone()).collect();
            if before != after_texts {
                for (k, l) in std::iter::once(&head).chain(body.iter()).enumerate() {
                    let _ = k;
                    if let Some(n) = converted
                        .iter()
                        .find(|c| c.at == l.at && !is_blank(&c.text))
                    {
                        if n.text.trim() != l.text.trim()
                            && !out.changes.iter().any(|c| c.line == l.at)
                        {
                            out.changes.push(Change {
                                line: l.at,
                                rule: CANVAS,
                                before: l.text.trim().to_string(),
                                after: n.text.trim().to_string(),
                            });
                        }
                    }
                }
            }
            result.extend(converted);
            result.extend(tail);
            i = j;
            continue;
        }
        result.push(Line {
            text: line.clone(),
            at: i + 1,
        });
        i += 1;
    }
    out.source = result
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    out.origin = result.iter().map(|l| l.at).collect();
    out.todos.sort_by_key(|t| t.line);
    out.todos.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_names_become_family_first() {
        assert_eq!(new_ease_name("easeOutCubic"), "cubicOut");
        assert_eq!(new_ease_name("easeInOutBack"), "backInOut");
        assert_eq!(new_ease_name("in_out_quad"), "quadInOut");
        assert_eq!(new_ease_name("inQuad"), "quadIn");
        assert_eq!(new_ease_name("elastic_out"), "elasticOut");
        assert_eq!(new_ease_name("easeIn"), "easeIn");
        assert_eq!(new_ease_name("linear"), "linear");
        assert_eq!(new_ease_name("cubicInOut"), "cubicInOut");
        assert_eq!(new_ease_name("wobble"), "");
    }

    #[test]
    fn a_scene_wide_draw_becomes_a_stage_actor() {
        let src = "libraries: canvas\n\ncanvasScene: width=400 height=300 background=\"#000000\"\n\n\tassets:\n\t\timage \"logo\" src=\"l.png\"\n\n\tstate:\n\t\tnumber angle = 0.0\n\n\ttween \"spin\":\n\t\tangle from=0 to=360\n\t\tduration = 2.0\n\t\tease = \"easeOutCubic\"\n\n\tdraw:\n\t\tcanvas.clear\n\t\tcanvas.image src=\"logo\" x=1 y=2 opacity=0.5\n\t\tcanvas.circle x=1 y=1 r=5 color=\"red\" filled=false\n\t\ton layer \"hud\":\n\t\t\tcanvas.text value=\"hi\" x=0 y=0\n\n\tonFrame: param=\"t\"\n\t\tangle = angle + 90.0 * t\n\n\tonPointerDown:\n\t\tangle = px\n";
        let out = rewrite(src, "app/canvas/scenes/Main.cln", None);
        let s = &out.source;
        assert!(s.contains("canvasScene: width=400 height=300\n"), "{s}");
        assert!(
            s.find("\tstate:").unwrap() < s.find("\tclass Stage can CanvasDraw").unwrap(),
            "{s}"
        );
        assert!(
            s.find("\tclass Stage").unwrap() < s.find("\tassets:").unwrap(),
            "{s}"
        );
        assert!(
            s.contains("\t\t\t\tvoid draw()\n\t\t\t\t\tcanvas.clear color=\"#000000\"\n"),
            "{s}"
        );
        assert!(s.contains("canvas.image \"logo\" x=1 y=2 alpha=0.5"), "{s}");
        assert!(
            s.contains("canvas.circle x=1 y=1 radius=5 stroke=1 strokeColor=\"red\""),
            "{s}"
        );
        assert!(
            s.contains("\t\t\t\tvoid onFrame(number t)\n\t\t\t\t\tangle = angle + 90.0 * t"),
            "{s}"
        );
        assert!(
            s.contains("\t\t\t\tvoid onPointerDown(number px, number py)"),
            "{s}"
        );
        assert!(s.contains("\tclass HudLayer can CanvasDraw"), "{s}");
        assert!(
            s.contains("canvas.text value=\"hi\" x=0 y=0 baseline=\"alphabetic\""),
            "{s}"
        );
        assert!(s.contains("ease = \"cubicOut\""), "{s}");
        assert!(
            s.ends_with("\tscene:\n\t\tStage\n\t\ton layer \"hud\":\n\t\t\tHudLayer\n"),
            "{s}"
        );
        assert!(out.todos.is_empty(), "{:?}", out.todos);
    }

    #[test]
    fn declarations_take_their_new_forms() {
        let src = "libraries: canvas\n\ncanvasScene: width=10 height=10\n\n\tstate:\n\t\tnumber shipX = 0.0\n\t\tnumber shipY = 0.0\n\t\tnumber shipAngle = 0.0\n\t\tnumber a = 0.0\n\n\tparticles \"p\":\n\t\tlifetime = 0.3..0.8\n\t\toverLifetime:\n\t\t\tsize = 1.0 -> 0.2\n\t\t\talpha = 1.0..0.0\n\n\ttween \"t\":\n\t\tshipX to=0\n\t\tshipY to=0\n\t\talong = \"loop\"\n\t\torient = true\n\t\tduration = 1.0\n\n\ttimeline \"tl\":\n\t\tat 0.0:\n\t\t\ttween \"t\"\n\n\tanimState \"f\":\n\t\ttransitions:\n\t\t\t\"a\" -> \"b\" when a > 1.0\n\n\tpath \"loop\":\n\t\tmoveTo x=0 y=0\n\t\tcurveTo x=1 y=1 cx=2 cy=2\n\t\tarcTo x=0 y=0 radius=5 startAngle=0 endAngle=3.141592653589793\n\t\tclosePath\n\n\tcamera:\n\t\tfollowX = shipX\n\t\tfollowY = shipY\n\n\tinit:\n\t\tscene.changeTo \"B\" transition=\"fade\"\n\t\taudio.masterVolume value=0.5\n\t\tcamera.shake intensity=2\n\n\tdraw:\n\t\tcanvas.clear\n";
        let out = rewrite(src, "main.cln", None);
        let s = &out.source;
        assert!(s.contains("size = 1.0 to 0.2"), "{s}");
        assert!(s.contains("lifetime = 0.3..0.8"), "{s}");
        assert!(s.contains("alpha = 1.0 to 0.0"), "{s}");
        assert!(s.contains("orient = shipAngle"), "{s}");
        assert!(s.contains("play tween \"t\""), "{s}");
        assert!(s.contains("\"a\" to \"b\" when a > 1.0"), "{s}");
        assert!(s.contains("quadTo x=1 y=1 cpX=2 cpY=2"), "{s}");
        assert!(s.contains("startAngle=0 endAngle=180"), "{s}");
        assert!(s.contains("closed = true"), "{s}");
        assert!(s.contains("smoothing = 0.92"), "{s}");
        assert!(
            s.contains("scene.changeTo \"B\" transition=\"fadeOut\" duration=0.5"),
            "{s}"
        );
        assert!(s.contains("audio.setMasterVolume volume=0.5"), "{s}");
        assert!(
            s.contains("camera.shake intensity=2 duration=0.3 falloff=\"easeOut\""),
            "{s}"
        );
    }

    #[test]
    fn what_has_no_rewrite_is_a_todo() {
        let src = "libraries: canvas\n\ncanvasScene: width=10 height=10\n\n\tonFrame:\n\t\tnumber m = input.mouseX\n\t\tcamera.setPosition x=1 y=1\n\n\tdraw:\n\t\tcanvas.beginPath\n\t\tif true\n\t\t\ton layer \"x\":\n\t\t\t\tcanvas.clear\n";
        let out = rewrite(src, "main.cln", None);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![6, 7, 10, 12], "{:?}", out.todos);
    }

    #[test]
    fn background_with_spaced_attributes_after_it() {
        let src = "libraries: canvas\n\ncanvasScene: width=10 background=bg  id = \"a\"\n\n\tdraw:\n\t\tcanvas.clear\n";
        let out = rewrite(src, "main.cln", None);
        assert!(
            out.source.contains("canvasScene: width=10 id = \"a\"\n"),
            "{}",
            out.source
        );
        assert!(
            out.source.contains("canvas.clear color=bg\n"),
            "{}",
            out.source
        );
    }

    #[test]
    fn a_scene_in_the_actor_form_is_untouched() {
        // Already migrated: values have their new meaning, so a second run
        // must change nothing (follow smoothing, arcTo degrees, text
        // defaults, `on layer` placement in scene:).
        let src = "libraries: canvas\n\ncanvasScene: width=10 height=10\n\n\tstate:\n\t\tnumber heroX = 0.0\n\n\tpath \"loop\":\n\t\tmoveTo x=0 y=0\n\t\tarcTo x=0 y=50 radius=50 startAngle=90 endAngle=270\n\t\tclosed = true\n\n\tcamera:\n\t\tfollowX = heroX\n\t\tsmoothing = 0.9\n\n\tscene:\n\t\tStage\n\t\ton layer \"hud\":\n\t\t\tHudLayer\n\nclass Stage\n\tcan CanvasDraw\n\n\tfunctions:\n\t\tvoid draw()\n\t\t\tcanvas.text value=\"hi\" x=0 y=0\n";
        let out = rewrite(src, "main.cln", None);
        assert_eq!(out.source, src);
        assert!(
            out.changes.is_empty(),
            "{:?}",
            out.changes
                .iter()
                .map(|c| c.after.clone())
                .collect::<Vec<_>>()
        );
        assert!(
            out.todos.is_empty(),
            "{:?}",
            out.todos
                .iter()
                .map(|t| t.message.clone())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn files_without_a_scene_are_untouched() {
        let src = "start:\n\tprint(\"x\")\n";
        let out = rewrite(src, "main.cln", None);
        assert_eq!(out.source, src);
        assert!(out.changes.is_empty());
    }
}
