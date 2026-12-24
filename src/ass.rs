//! Разбор субтитров ASS/SSA: стили, теги оформления и простые рисунки.

use std::ops::Range;
use std::sync::Arc;

/// Цвет: красный, зелёный, синий, непрозрачность.
pub type Color = [f32; 4];
pub type Point = [f32; 2];

/// Вид текста. Все размеры в единицах сценария.
#[derive(Clone, PartialEq, Debug)]
pub struct Look {
    pub font: Arc<str>,
    pub size: f32,
    pub weight: u32,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub fill: Color,
    /// Цвет ещё не спетых слов.
    pub second: Color,
    pub edge: Color,
    pub shade: Color,
    /// Обводка по ширине и по высоте.
    pub border: Point,
    /// Сдвиг тени вправо и вниз.
    pub shadow: Point,
    /// Размытие краёв: теги blur и be.
    pub blur: f32,
    pub soft: f32,
    pub sx: f32,
    pub sy: f32,
    pub spacing: f32,
    /// Повороты вокруг осей X, Y, Z в градусах и наклоны: вбок и вверх.
    pub turn: [f32; 3],
    pub shear: Point,
    /// Непрозрачная плашка вместо обводки.
    pub boxed: bool,
}

impl Default for Look {
    fn default() -> Self {
        Look {
            font: "Arial".into(),
            size: 18.0,
            weight: 400,
            italic: false,
            underline: false,
            strike: false,
            fill: [1.0; 4],
            second: [1.0, 0.0, 0.0, 1.0],
            edge: [0.0, 0.0, 0.0, 1.0],
            shade: [0.0, 0.0, 0.0, 1.0],
            border: [2.0; 2],
            shadow: [2.0; 2],
            blur: 0.0,
            soft: 0.0,
            sx: 1.0,
            sy: 1.0,
            spacing: 0.0,
            turn: [0.0; 3],
            shear: [0.0; 2],
            boxed: false,
        }
    }
}

fn mix<const N: usize>(a: [f32; N], b: [f32; N], k: f32) -> [f32; N] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * k)
}

impl Look {
    /// Сдвигает вид к другому: k от 0 до 1. Шрифт и начертание плавно не меняются.
    fn toward(&mut self, b: &Look, k: f32) {
        let one = |a: &mut f32, b: f32| *a += (b - *a) * k;
        one(&mut self.size, b.size);
        one(&mut self.blur, b.blur);
        one(&mut self.soft, b.soft);
        one(&mut self.sx, b.sx);
        one(&mut self.sy, b.sy);
        one(&mut self.spacing, b.spacing);
        self.border = mix(self.border, b.border, k);
        self.shear = mix(self.shear, b.shear, k);
        self.turn = mix(self.turn, b.turn, k);
        self.shadow = mix(self.shadow, b.shadow, k);
        self.fill = mix(self.fill, b.fill, k);
        self.second = mix(self.second, b.second, k);
        self.edge = mix(self.edge, b.edge, k);
        self.shade = mix(self.shade, b.shade, k);
    }
}

struct Style {
    name: String,
    look: Look,
    align: u8,
    margin: [f32; 3],
}

pub struct Event {
    pub start: f64,
    pub end: f64,
    pub layer: i32,
    /// Место в файле: при равных слоях позднее рисуется поверх.
    pub order: u32,
    style: usize,
    /// Отступы слева, справа и по вертикали.
    pub margin: [f32; 3],
    text: Range<usize>,
}

pub struct Doc {
    src: String,
    styles: Vec<Style>,
    pub events: Vec<Event>,
    /// Самый поздний конец среди реплик до этой включительно.
    reach: Vec<f64>,
    /// Размер холста, для которого заданы координаты.
    pub size: Point,
    wrap: u8,
    /// Обводка растёт вместе с видео.
    pub scaled: bool,
    /// Сдвигать соседние буквы вроде «AV»: только если просят, как в эталоне.
    pub kern: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Seg {
    pub look: Look,
    pub text: String,
    /// Не ноль: в text команды рисунка, а это их масштаб.
    pub draw: f32,
    /// На сколько рисунок опущен относительно строки.
    pub low: f32,
    pub sing: Option<Sing>,
}

/// Слог караоке: когда поётся, в миллисекундах от начала реплики.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Sing {
    from: f32,
    to: f32,
    pub how: Way,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Way {
    /// Цвет меняется сразу.
    Jump,
    /// Цвет заливает слог слева направо.
    Sweep,
    /// До своей очереди слог без обводки.
    Edge,
}

impl Sing {
    /// Какая доля слога спета.
    pub fn done(&self, t: f32) -> f32 {
        match self.how {
            Way::Sweep if self.to > self.from => ((t - self.from) / (self.to - self.from)).clamp(0.0, 1.0),
            _ if t >= self.from => 1.0,
            _ => 0.0,
        }
    }
}

/// Маска из контура.
#[derive(Clone, PartialEq, Debug)]
pub struct Mask {
    pub draw: f32,
    pub path: String,
}

/// Реплика на заданный момент.
#[derive(Clone, PartialEq, Debug)]
pub struct Line {
    /// Место как на цифровой клавиатуре: 2 внизу по центру, 7 вверху слева.
    pub align: u8,
    pub wrap: u8,
    pub pos: Option<Point>,
    path: Option<[f32; 6]>,
    pub origin: Option<Point>,
    fade: Option<[f32; 7]>,
    pub clip: Option<[f32; 4]>,
    pub mask: Option<Mask>,
    /// Маска наоборот: показывать всё, кроме неё.
    pub hole: bool,
    pub segs: Vec<Seg>,
    /// Есть плавные изменения вида, разбирать надо на каждый кадр.
    pub live: bool,
}

impl Line {
    /// Насколько спета вся реплика: меняется, только когда есть что перерисовать.
    pub fn sung(&self, t: f32) -> f32 {
        self.segs.iter().filter_map(|s| s.sing).map(|s| s.done(t)).sum()
    }

    /// Точка привязки и непрозрачность; t и len в миллисекундах от начала реплики.
    pub fn at(&self, t: f32, len: f32) -> (Option<Point>, f32) {
        let pos = match self.path {
            Some([x1, y1, x2, y2, a, b]) => {
                let (a, b) = if b > a { (a, b) } else { (0.0, len) };
                Some(mix([x1, y1], [x2, y2], ((t - a) / (b - a).max(1.0)).clamp(0.0, 1.0)))
            }
            None => self.pos,
        };
        let alpha = self.fade.map_or(1.0, |[a1, a2, a3, t1, t2, t3, t4]| {
            let ramp = |a: f32, b: f32, from: f32, to: f32| a + (b - a) * ((t - from) / (to - from).max(1.0)).clamp(0.0, 1.0);
            let a = match t {
                _ if t < t1 => a1,
                _ if t < t2 => ramp(a1, a2, t1, t2),
                _ if t < t3 => a2,
                _ if t < t4 => ramp(a2, a3, t3, t4),
                _ => a3,
            };
            1.0 - (a / 255.0).clamp(0.0, 1.0)
        });
        (pos, alpha)
    }
}

/// Число в начале строки; остаток не важен.
fn num(s: &str) -> Option<f32> {
    let s = s.trim();
    let n = s.char_indices().take_while(|&(i, c)| c.is_ascii_digit() || c == '.' || (i == 0 && (c == '-' || c == '+'))).count();
    s[..n].parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(-1e5, 1e5))
}

fn hex(s: &str) -> Option<u32> {
    let s = s.trim().trim_start_matches(['&', 'H', 'h']);
    let n = s.bytes().take_while(u8::is_ascii_hexdigit).count();
    u32::from_str_radix(&s[n.saturating_sub(8)..n], 16).ok()
}

fn rgb(v: u32) -> [f32; 3] {
    [0, 8, 16].map(|s| (v >> s & 255) as f32 / 255.0)
}

/// Цвет из стиля: «&HAABBGGRR» или десятичное число в старых файлах. AA это прозрачность.
fn color(s: &str) -> Color {
    let v = if s.contains(['H', 'h']) { hex(s) } else { s.trim().parse::<i64>().ok().map(|v| v as u32) }.unwrap_or(0);
    let [r, g, b] = rgb(v);
    [r, g, b, 1.0 - (v >> 24) as f32 / 255.0]
}

pub fn stamp(s: &str) -> Option<f64> {
    s.trim().split(':').try_fold(0.0, |t, p| Some(t * 60.0 + p.parse::<f64>().ok()?)).filter(|t| t.is_finite())
}

/// Место из старого формата SSA: 1–3 внизу, 5–7 вверху, 9–11 посередине.
fn old_align(v: u8) -> u8 {
    match v {
        1..=3 => v,
        5..=7 => v + 2,
        9..=11 => v - 5,
        _ => 2,
    }
}

pub fn is_ass(s: &str) -> bool {
    s.lines().take(60).any(|l| {
        let l = l.trim();
        l.eq_ignore_ascii_case("[Script Info]") || l.eq_ignore_ascii_case("[Events]")
    })
}

impl Doc {
    pub fn parse(src: String) -> Doc {
        let (mut styles, mut events, mut fields): (Vec<Style>, Vec<Event>, Vec<String>) = Default::default();
        let (mut x, mut y, mut wrap, mut scaled, mut part, mut old, mut kern) = (0.0, 0.0, 0, false, String::new(), false, false);
        let base = src.as_ptr() as usize;
        for l in src.lines() {
            let l = l.trim();
            if l.starts_with('[') {
                part = l.to_ascii_lowercase();
                old = part == "[v4 styles]";
                fields.clear();
                continue;
            }
            let Some((k, v)) = l.split_once(':') else { continue };
            if part == "[script info]" {
                match k.trim().to_ascii_lowercase().as_str() {
                    "playresx" => x = num(v).unwrap_or(0.0),
                    "playresy" => y = num(v).unwrap_or(0.0),
                    "wrapstyle" => wrap = num(v).unwrap_or(0.0) as u8,
                    "scaledborderandshadow" => scaled = v.trim().eq_ignore_ascii_case("yes") || v.trim() == "1",
                    "kerning" => kern = v.trim().eq_ignore_ascii_case("yes") || v.trim() == "1",
                    _ => {}
                }
                continue;
            }
            if k == "Format" {
                fields = v.split(',').map(|f| f.trim().to_ascii_lowercase()).collect();
                continue;
            }
            // Текст идёт последним, запятые в нём свои.
            let vals: Vec<&str> = v.splitn(fields.len().max(1), ',').collect();
            let get = |k: &str| fields.iter().position(|f| f == k).and_then(|i| vals.get(i)).map_or("", |v| v.trim());
            let n = |k: &str, d: f32| num(get(k)).unwrap_or(d);
            let margin = || [n("marginl", 0.0), n("marginr", 0.0), n("marginv", 0.0)];
            if part.contains("styles") && k == "Style" {
                let a = n("alignment", 2.0) as u8;
                styles.push(Style {
                    name: get("name").trim_start_matches('*').into(),
                    align: if old { old_align(a) } else { a.clamp(1, 9) },
                    margin: margin(),
                    look: Look {
                        font: get("fontname").into(),
                        size: n("fontsize", 18.0),
                        weight: if n("bold", 0.0) != 0.0 { 700 } else { 400 },
                        italic: n("italic", 0.0) != 0.0,
                        underline: n("underline", 0.0) != 0.0,
                        strike: n("strikeout", 0.0) != 0.0,
                        fill: color(get("primarycolour")),
                        second: color(get("secondarycolour")),
                        edge: color(get(if old { "backcolour" } else { "outlinecolour" })),
                        shade: color(get("backcolour")),
                        border: [n("outline", 2.0).max(0.0); 2],
                        shadow: [n("shadow", 0.0).max(0.0); 2],
                        blur: 0.0,
                        soft: 0.0,
                        sx: n("scalex", 100.0) / 100.0,
                        sy: n("scaley", 100.0) / 100.0,
                        spacing: n("spacing", 0.0),
                        turn: [0.0, 0.0, n("angle", 0.0)],
                        shear: [0.0; 2],
                        boxed: n("borderstyle", 1.0) == 3.0,
                    },
                });
            } else if part == "[events]" && k == "Dialogue" {
                let (Some(start), Some(end)) = (stamp(get("start")), stamp(get("end"))) else { continue };
                let Some(text) = fields.iter().position(|f| f == "text").and_then(|i| vals.get(i)) else { continue };
                if end <= start || text.is_empty() || events.len() >= 300_000 {
                    continue;
                }
                let name = get("style").trim_start_matches('*');
                let from = text.as_ptr() as usize - base;
                events.push(Event {
                    start,
                    end,
                    layer: n("layer", 0.0) as i32,
                    order: events.len() as u32,
                    style: styles.iter().rposition(|s| s.name == name).or_else(|| styles.iter().position(|s| s.name == "Default")).unwrap_or(0),
                    margin: margin(),
                    text: from..from + text.len(),
                });
            }
        }
        if styles.is_empty() {
            styles.push(Style { name: "Default".into(), look: Look::default(), align: 2, margin: [10.0; 3] });
        }
        for e in &mut events {
            // Ноль в реплике означает «как в стиле».
            for (m, s) in e.margin.iter_mut().zip(styles[e.style].margin) {
                if *m == 0.0 {
                    *m = s;
                }
            }
        }
        events.sort_by(|a, b| a.start.total_cmp(&b.start));
        let reach = events.iter().scan(0.0, |m: &mut f64, e| { *m = m.max(e.end); Some(*m) }).collect();
        let size = match (x > 0.0, y > 0.0) {
            (true, true) => [x, y],
            (true, false) => [x, if x == 1280.0 { 1024.0 } else { x * 0.75 }],
            (false, true) => [if y == 1024.0 { 1280.0 } else { y / 0.75 }, y],
            _ => [384.0, 288.0],
        };
        Doc { src, styles, events, reach, size, wrap: wrap.min(3), scaled, kern }
    }

    /// Номера реплик на момент t в порядке рисования.
    pub fn active(&self, t: f64) -> Vec<usize> {
        let n = self.events.partition_point(|e| e.start <= t);
        let mut v: Vec<usize> = (0..n).rev().take_while(|&i| self.reach[i] > t).filter(|&i| self.events[i].end > t).collect();
        v.sort_by_key(|&i| (self.events[i].layer, self.events[i].order));
        v
    }

    /// Просто текст на момент t: без оформления, рисунков и повторов.
    pub fn plain(&self, t: f64) -> String {
        let mut v: Vec<String> = vec![];
        for i in self.active(t) {
            let l = self.line(i, t);
            let s: String = l.segs.iter().filter(|s| s.draw == 0.0).map(|s| s.text.as_str()).collect();
            let s = s.trim();
            // Сложные надписи бывают из десятков слоёв с одним и тем же текстом.
            if !s.is_empty() && v.len() < 6 && !v.iter().any(|o| o == s) {
                v.push(s.into());
            }
        }
        v.join("\n")
    }

    /// Текст реплики одной строкой.
    pub fn said(&self, i: usize) -> String {
        let l = self.line(i, self.events[i].start);
        let s: String = l.segs.iter().filter(|s| s.draw == 0.0).map(|s| s.text.as_str()).collect();
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Разбирает реплику i на момент t.
    pub fn line(&self, i: usize, t: f64) -> Line {
        let e = &self.events[i];
        let st = &self.styles[e.style];
        let mut c = Reader { doc: self, base: &st.look, t: ((t - e.start) * 1000.0) as f32, len: ((e.end - e.start) * 1000.0) as f32, draw: 0.0, low: 0.0, deep: 0, sing: None, sang: 0.0 };
        let mut l = Line { align: st.align, wrap: self.wrap, pos: None, path: None, origin: None, fade: None, clip: None, mask: None, hole: false, segs: vec![], live: false };
        let mut look = st.look.clone();
        let mut rest = &self.src[e.text.clone()];
        while !rest.is_empty() {
            if rest.starts_with('{')
                && let Some(n) = rest.find('}')
            {
                c.tags(&rest[1..n], &mut l, &mut look);
                rest = &rest[n + 1..];
                continue;
            }
            let n = rest.char_indices().skip(1).find(|c| c.1 == '{' && rest.as_bytes()[c.0 - 1] != b'\\').map_or(rest.len(), |c| c.0);
            let (raw, tail) = rest.split_at(n);
            rest = tail;
            let text = if c.draw > 0.0 { raw.into() } else { raw.replace("\\N", "\n").replace("\\n", if l.wrap == 2 { "\n" } else { " " }).replace("\\h", "\u{a0}").replace("\\{", "{").replace("\\}", "}") };
            match l.segs.last_mut() {
                Some(s) if s.look == look && s.draw == c.draw && s.sing == c.sing => s.text.push_str(&text),
                _ => l.segs.push(Seg { look: look.clone(), text, draw: c.draw, low: c.low, sing: c.sing }),
            }
        }
        l
    }
}

/// Теги; из похожих имён («b», «bord») подходит самое длинное.
const TAGS: [&str; 45] = [
    "xshad", "yshad", "alpha", "iclip", "xbord", "ybord", "blur", "bord", "clip", "fade", "fscx", "fscy", "move", "shad", "fad", "fax", "fay", "frx", "fry", "frz", "fsp", "org", "pos", "pbo", "1c", "2c", "3c", "4c",
    "1a", "2a", "3a", "4a", "an", "be", "fn", "fr", "fs", "kf", "ko", "a", "b", "c", "i", "k", "p",
];
const SHORT: [&str; 6] = ["q", "r", "s", "t", "u", "K"];

struct Reader<'a> {
    doc: &'a Doc,
    base: &'a Look,
    t: f32,
    len: f32,
    draw: f32,
    low: f32,
    /// Вложенность \t: в испорченном файле она бывает любой.
    deep: u8,
    /// Нынешний слог и время, до которого слоги уже расписаны.
    sing: Option<Sing>,
    sang: f32,
}

impl Reader<'_> {
    fn tags(&mut self, s: &str, l: &mut Line, look: &mut Look) {
        let mut rest = s;
        while let Some(i) = rest.find('\\') {
            let s = &rest[i + 1..];
            // До следующего тега вне скобок.
            let mut depth = 0;
            let end = s.find(|c| match c {
                '(' => { depth += 1; false }
                ')' => { depth -= 1; false }
                _ => c == '\\' && depth <= 0,
            });
            let (tag, tail) = s.split_at(end.unwrap_or(s.len()));
            rest = tail;
            let tag = tag.trim();
            if let Some(name) = TAGS.iter().chain(&SHORT).find(|n| tag.starts_with(**n)) {
                self.tag(name, tag[name.len()..].trim(), l, look);
            }
        }
    }

    fn tag(&mut self, name: &str, arg: &str, l: &mut Line, look: &mut Look) {
        let base = self.base;
        let inner = arg.trim_start_matches('(').strip_suffix(')').unwrap_or(arg.trim_start_matches('('));
        let list: Vec<f32> = inner.split(',').map_while(num).collect();
        let v = num(arg);
        let flag = |d: bool| v.map_or(d, |v| v != 0.0);
        // Пустой цвет возвращает цвет стиля; прозрачность хранится отдельно.
        let paint = |c: &mut Color, d: Color| {
            let [r, g, b] = hex(arg).map_or([d[0], d[1], d[2]], rgb);
            *c = [r, g, b, c[3]];
        };
        let fade = |c: &mut Color, d: Color| c[3] = hex(arg).map_or(d[3], |a| 1.0 - (a & 255) as f32 / 255.0);
        match name {
            "fn" => look.font = if arg.is_empty() || arg == "0" { base.font.clone() } else { arg.into() },
            "fs" => {
                look.size = match v {
                    Some(v) if arg.starts_with(['+', '-']) => look.size * (1.0 + v / 10.0),
                    Some(v) => v,
                    None => base.size,
                };
                if look.size <= 0.0 {
                    look.size = base.size;
                }
            }
            "b" => {
                look.weight = match v.map(|v| v as u32) {
                    Some(0) => 400,
                    Some(1) => 700,
                    Some(w @ 100..=900) => w,
                    _ => base.weight,
                }
            }
            "i" => look.italic = flag(base.italic),
            "u" => look.underline = flag(base.underline),
            "s" => look.strike = flag(base.strike),
            "c" | "1c" => paint(&mut look.fill, base.fill),
            "2c" => paint(&mut look.second, base.second),
            "3c" => paint(&mut look.edge, base.edge),
            "4c" => paint(&mut look.shade, base.shade),
            "1a" => fade(&mut look.fill, base.fill),
            "2a" => fade(&mut look.second, base.second),
            "3a" => fade(&mut look.edge, base.edge),
            "4a" => fade(&mut look.shade, base.shade),
            "alpha" => {
                fade(&mut look.fill, base.fill);
                fade(&mut look.second, base.second);
                fade(&mut look.edge, base.edge);
                fade(&mut look.shade, base.shade);
            }
            "bord" => look.border = v.map_or(base.border, |v| [v.max(0.0); 2]),
            "xbord" => look.border[0] = v.unwrap_or(base.border[0]).max(0.0),
            "ybord" => look.border[1] = v.unwrap_or(base.border[1]).max(0.0),
            "shad" => look.shadow = v.map_or(base.shadow, |v| [v.max(0.0); 2]),
            "xshad" => look.shadow[0] = v.unwrap_or(base.shadow[0]),
            "yshad" => look.shadow[1] = v.unwrap_or(base.shadow[1]),
            "blur" => look.blur = v.unwrap_or(0.0).clamp(0.0, 100.0),
            "be" => look.soft = v.unwrap_or(0.0).clamp(0.0, 127.0),
            "k" | "K" | "kf" | "ko" => {
                let from = self.sang;
                self.sang += v.unwrap_or(100.0) * 10.0;
                let how = match name {
                    "k" => Way::Jump,
                    "ko" => Way::Edge,
                    _ => Way::Sweep,
                };
                self.sing = Some(Sing { from, to: self.sang, how });
            }
            "fscx" => look.sx = v.map_or(base.sx, |v| v / 100.0).max(0.0),
            "fscy" => look.sy = v.map_or(base.sy, |v| v / 100.0).max(0.0),
            "fsp" => look.spacing = v.unwrap_or(base.spacing),
            "fr" | "frz" => look.turn[2] = v.unwrap_or(base.turn[2]),
            "frx" => look.turn[0] = v.unwrap_or(0.0),
            "fry" => look.turn[1] = v.unwrap_or(0.0),
            "fax" => look.shear[0] = v.unwrap_or(0.0).clamp(-100.0, 100.0),
            "fay" => look.shear[1] = v.unwrap_or(0.0).clamp(-100.0, 100.0),
            "pbo" => self.low = v.unwrap_or(0.0),
            "p" => self.draw = v.filter(|v| *v >= 1.0).map_or(0.0, |v| 0.5f32.powi(v as i32 - 1)),
            "q" => l.wrap = v.map_or(self.doc.wrap, |v| (v as u8).min(3)),
            "an" => l.align = v.map(|v| v as u8).filter(|v| (1..=9).contains(v)).unwrap_or(l.align),
            "a" => l.align = v.map_or(l.align, |v| old_align(v as u8)),
            "r" => *look = self.doc.styles.iter().find(|s| !arg.is_empty() && s.name == arg).map_or(base, |s| &s.look).clone(),
            "pos" if l.pos.is_none() && l.path.is_none() => l.pos = list.first_chunk().copied(),
            "org" => l.origin = list.first_chunk().copied(),
            "move" if l.pos.is_none() && l.path.is_none() => {
                if let Some(&[a, b, c, d]) = list.first_chunk() {
                    l.path = Some([a, b, c, d, list.get(4).copied().unwrap_or(0.0), list.get(5).copied().unwrap_or(0.0)]);
                }
            }
            "fad" | "fade" => {
                if let Some(f) = list.first_chunk::<7>() {
                    l.fade = Some(*f);
                } else if let Some(&[a, b]) = list.first_chunk() {
                    l.fade = Some([255.0, 0.0, 255.0, 0.0, a, self.len - b, self.len]);
                }
            }
            "clip" | "iclip" => {
                let (draw, path) = match inner.split_once(',') {
                    Some((k, p)) if p.contains('m') => (num(k).unwrap_or(1.0), p),
                    _ => (1.0, inner),
                };
                if path.contains('m') {
                    (l.mask, l.clip) = (Some(Mask { draw: 0.5f32.powf(draw.clamp(1.0, 20.0) - 1.0), path: path.into() }), None);
                } else if let Some(r) = list.first_chunk() {
                    (l.clip, l.mask) = (Some(*r), None);
                }
                l.hole = name == "iclip";
            }
            "t" => {
                l.live = true;
                let Some(n) = inner.find('\\') else { return };
                let list: Vec<f32> = inner[..n].split(',').map_while(num).collect();
                let (a, b, power) = match list[..] {
                    [p] => (0.0, self.len, p),
                    [a, b] => (a, b, 1.0),
                    [a, b, p, ..] => (a, b, p),
                    _ => (0.0, self.len, 1.0),
                };
                let b = if b == 0.0 { self.len } else { b };
                let k = if self.t < a { 0.0 } else if self.t >= b { 1.0 } else { ((self.t - a) / (b - a)).powf(power.max(0.0)) };
                let (mut to, clip) = (look.clone(), l.clip);
                if self.deep < 3 {
                    self.deep += 1;
                    self.tags(&inner[n..], l, &mut to);
                    self.deep -= 1;
                }
                look.toward(&to, k);
                if let (Some(a), Some(b)) = (clip, l.clip) {
                    l.clip = Some(mix(a, b, k));
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Step {
    Move(Point),
    Line(Point),
    Curve(Point, Point, Point),
}

/// Команды рисунка: m, n, l, b; s, p и c это сплайн, его переводим в обычные кривые.
pub fn drawing(s: &str) -> Vec<Step> {
    let (mut v, mut cmd, mut pts, mut half) = (vec![], ' ', Vec::<Point>::new(), None);
    let (mut now, mut spline) = ([0.0; 2], Vec::<Point>::new());
    for w in s.split_whitespace().take(40_000) {
        if let Some(n) = num(w) {
            let Some(x) = half.take() else {
                half = Some(n);
                continue;
            };
            now = [x, n];
            pts.push(now);
            match cmd {
                'm' | 'n' => v.push(Step::Move(now)),
                'b' if pts.len() < 3 => continue,
                'b' => v.push(Step::Curve(pts[0], pts[1], pts[2])),
                'l' => v.push(Step::Line(now)),
                's' | 'p' => bow(&mut v, &mut spline, now),
                _ => {}
            }
            pts.clear();
        } else {
            cmd = w.chars().next().unwrap_or(' ');
            match cmd {
                'p' if !spline.is_empty() => {}
                // Замкнуть сплайн: он проходит через свои первые точки ещё раз.
                'c' => {
                    for p in spline.iter().take(3).copied().collect::<Vec<_>>() {
                        bow(&mut v, &mut spline, p);
                    }
                    spline.clear();
                }
                _ => spline = vec![now],
            }
            pts.clear();
            half = None;
        }
    }
    v
}

/// Добавляет точку сплайна; каждые четыре подряд дают один изгиб.
fn bow(v: &mut Vec<Step>, all: &mut Vec<Point>, p: Point) {
    all.push(p);
    let Some(&[a, b, c, d]) = all.last_chunk() else { return };
    let at = |k: [f32; 4]| [0, 1].map(|i| (a[i] * k[0] + b[i] * k[1] + c[i] * k[2] + d[i] * k[3]) / 6.0);
    if all.len() == 4 {
        let from = at([1.0, 4.0, 1.0, 0.0]);
        match v.last_mut() {
            Some(Step::Move(m)) => *m = from,
            _ => v.push(Step::Line(from)),
        }
    }
    v.push(Step::Curve(at([0.0, 4.0, 2.0, 0.0]), at([0.0, 2.0, 4.0, 0.0]), at([0.0, 1.0, 4.0, 1.0])));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn doc(text: &str) -> Doc {
        Doc::parse(format!("[Script Info]\r\nPlayResX: 1280\r\nPlayResY: 720\r\nScaledBorderAndShadow: yes\r\n\r\n[V4+ Styles]\r\nFormat: Name, Fontname, Fontsize, PrimaryColour, OutlineColour, BackColour, Bold, Outline, Shadow, Alignment, MarginL, MarginR, MarginV\r\nStyle: Default,Georgia,40,&H00FFFFFF,&H00112233,&H80000000,-1,3,1,2,10,20,30\r\nStyle: Знак,Arial,20,&H000000FF,&H0,&H0,0,0,0,8,1,1,1\r\n\r\n[Events]\r\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\r\nDialogue: 0,0:00:01.00,0:00:03.00,Default,,0,0,5,,{text}\r\n"))
    }
    #[test]
    fn reads_styles_and_text() {
        let d = doc("{\\i1}При{коммент}вет{\\i0}, \\Nмир, да");
        assert_eq!((d.size, d.events[0].margin, d.scaled), ([1280.0, 720.0], [10.0, 20.0, 5.0], true));
        let l = d.line(0, 1.0);
        assert_eq!(l.segs.len(), 2);
        assert_eq!((&*l.segs[0].text, &*l.segs[1].text), ("Привет", ", \nмир, да"));
        let k = &l.segs[0].look;
        assert_eq!((&*k.font, k.size, k.weight, k.italic, k.border), ("Georgia", 40.0, 700, true, [3.0; 2]));
        assert_eq!(k.edge, [0x33 as f32 / 255.0, 0x22 as f32 / 255.0, 0x11 as f32 / 255.0, 1.0]);
        assert!((k.shade[3] - 0.498).abs() < 0.01);
        assert_eq!((d.plain(1.0), d.plain(3.0)), ("Привет, \nмир, да".into(), String::new()));
    }
    #[test]
    fn reads_tags() {
        let l = doc("{\\an7\\pos(10,20.5)\\bord1.5\\b0\\c&H0000FF&\\1a&H80&\\fnComic Sans MS\\fs+5\\frz-30\\fad(200,400)\\clip(1,2,3,4)}A{\\rЗнак}B{\\fs}").line(0, 1.0);
        let k = &l.segs[0].look;
        assert_eq!((l.align, l.pos, l.clip), (7, Some([10.0, 20.5]), Some([1.0, 2.0, 3.0, 4.0])));
        assert_eq!((k.border, k.weight, &*k.font, k.size, k.turn[2]), ([1.5; 2], 400, "Comic Sans MS", 60.0, -30.0));
        assert_eq!(k.fill[..3], [1.0, 0.0, 0.0]);
        assert!((k.fill[3] - 0.498).abs() < 0.01);
        assert_eq!((&*l.segs[1].look.font, l.segs[1].look.size), ("Arial", 20.0));
        assert_eq!([0.0, 100.0, 200.0, 1000.0, 1800.0, 2000.0].map(|t| l.at(t, 2000.0).1), [0.0, 0.5, 1.0, 1.0, 0.5, 0.0]);
    }
    #[test]
    fn animates() {
        let d = doc("{\\alpha&HFF&\\t(0,1000,\\alpha&H00&\\fs80\\clip(0,0,9,9))\\move(0,0,100,50)}A");
        let l = d.line(0, 1.5);
        assert!(l.live && (l.segs[0].look.fill[3] - 0.5).abs() < 0.01 && l.segs[0].look.size == 60.0);
        assert_eq!(l.at(1000.0, 2000.0).0, Some([50.0, 25.0]));
        assert_eq!(d.line(0, 2.9).segs[0].look.fill[3], 1.0);
    }
    #[test]
    fn draws_and_survives_garbage() {
        let l = doc("{\\p1}m 0 0 l 10 0 b 1 2 3 4 5 6{\\p0}текст").line(0, 1.0);
        assert_eq!((l.segs[0].draw, l.segs[1].draw), (1.0, 0.0));
        assert_eq!(drawing(&l.segs[0].text), [Step::Move([0.0, 0.0]), Step::Line([10.0, 0.0]), Step::Curve([1.0, 2.0], [3.0, 4.0], [5.0, 6.0])]);
        for s in ["{", "{\\", "{\\t(\\t(\\", "{\\pos(,)}а{\\fs-99}б", "{\\c}{\\fn}{\\r}{\\move(1,2)}ё{", "}{\\p9999}m 1", "\\", "{\\t(5,1,\\fs1e9)}я", "{\\1c&HЖЖ&\\fad(1)}ж"] {
            let d = doc(s);
            for i in 0..d.events.len() {
                let _ = (d.line(i, 1.0), d.line(i, 2.5));
            }
        }
        let d = doc(&format!("{{{}}}а", "\\t(".repeat(100_000)));
        assert_eq!(d.plain(1.0), "а");
        assert!(Doc::parse("мусор: да\n[Events]\nDialogue: x".into()).events.is_empty());
    }
    #[test]
    fn sings_and_masks() {
        let l = doc("{\\2c&H00FF00&\\k50}раз{\\kf100}два{\\ko20}три").line(0, 1.0);
        assert_eq!(l.segs.len(), 3);
        assert_eq!(l.segs[0].look.second[..3], [0.0, 1.0, 0.0]);
        assert_eq!([0.0, 400.0, 1000.0, 1500.0, 1700.0].map(|t| l.sung(t)), [1.0, 1.0, 1.5, 3.0, 3.0]);
        let l = doc("{\\iclip(2,m 0 0 l 10 0 10 10)\\blur3\\be2\\shad4\\yshad-1}А").line(0, 1.0);
        let m = l.mask.unwrap();
        assert_eq!((m.draw, l.hole, drawing(&m.path).len()), (0.5, true, 3));
        let k = &l.segs[0].look;
        assert_eq!((k.blur, k.soft, k.shadow), (3.0, 2.0, [4.0, -1.0]));
    }
    #[test]
    fn bends_and_escapes() {
        let l = doc("{\\fax0.5\\fay-0.2\\xbord4\\p1\\pbo7}m 0 0{\\p0}а \\{б\\}").line(0, 1.0);
        let k = &l.segs[0].look;
        assert_eq!((k.shear, k.border, l.segs[0].low, &*l.segs[1].text), ([0.5, -0.2], [4.0, 3.0], 7.0, "а {б}"));
        // Замкнутый сплайн из пяти точек это пять изгибов, и начинается он там же, где кончается.
        let v = drawing("m 0 0 s 100 0 200 100 100 200 0 100 c");
        let (Some(Step::Move(a)), Some(Step::Curve(_, _, b))) = (v.first(), v.last()) else { panic!("{v:?}") };
        assert!(v.len() == 6 && (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01, "{v:?}");
    }
    #[test]
    fn finds_active() {
        let mut s = String::from("[Events]\nFormat: Layer, Start, End, Text\nDialogue: 1,0:00:00.00,0:10:00.00,знак\n");
        for i in 0..50 {
            s += &format!("Dialogue: 0,0:00:{i:02}.00,0:00:{i:02}.90,{i}\n");
        }
        let d = Doc::parse(s);
        assert_eq!((d.plain(40.5), d.plain(40.95), d.plain(600.0)), ("40\nзнак".into(), "знак".into(), String::new()));
    }
}
