//! Субтитры: поиск файлов рядом с видео, разбор SRT и VTT.

use crate::lang::{self, Label};
use std::path::{Path, PathBuf};

use crate::ass;
use crate::pics::Pics;

#[derive(Debug, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Загруженные субтитры: простые реплики или ASS с оформлением.
pub enum Lines {
    Plain(Vec<Cue>),
    Ass(Box<ass::Doc>),
    /// Картинки с Blu-ray и DVD.
    Pics(Pics),
}

impl Default for Lines {
    fn default() -> Self {
        Lines::Plain(vec![])
    }
}

impl Lines {
    pub fn parse(s: String) -> Lines {
        if ass::is_ass(&s) { Lines::Ass(Box::new(ass::Doc::parse(s))) } else { Lines::Plain(parse(&s)) }
    }
    pub fn is_empty(&self) -> bool {
        match self {
            Lines::Plain(v) => v.is_empty(),
            Lines::Ass(d) => d.events.is_empty(),
            Lines::Pics(_) => false,
        }
    }
    /// Текст на момент t без оформления.
    pub fn at(&self, t: f64) -> String {
        match self {
            Lines::Plain(v) => at(v, t),
            Lines::Ass(d) => d.plain(t),
            Lines::Pics(_) => String::new(),
        }
    }
    /// Начало соседней реплики: d 1 следующая, -1 прошлая.
    pub fn near(&self, t: f64, d: i32) -> Option<f64> {
        match self {
            Lines::Plain(v) => beside_t(v.len(), t, d, |i| v[i].start, |_| true),
            // Рисунки без слов репликами не считаем.
            Lines::Ass(a) => beside_t(a.events.len(), t, d, |i| a.events[i].start, |i| !a.said(i).is_empty()),
            Lines::Pics(p) => p.near(t, d),
        }
    }
    /// Все реплики строками: для поиска.
    pub fn all(&self) -> Vec<(f64, String)> {
        let mut v: Vec<(f64, String)> = match self {
            Lines::Plain(v) => v.iter().map(|c| (c.start, c.text.replace('\n', " "))).collect(),
            Lines::Ass(d) => (0..d.events.len()).map(|i| (d.events[i].start, d.said(i))).collect(),
            Lines::Pics(_) => vec![],
        };
        v.retain(|l| !l.1.is_empty());
        // Сложные надписи: десятки слоёв и кадров с одним текстом.
        v.dedup_by(|a, b| a.1 == b.1);
        v
    }
}

/// Ближайшее начало после t или перед ним среди n по порядку.
fn beside_t(n: usize, t: f64, d: i32, start: impl Fn(usize) -> f64, fits: impl Fn(usize) -> bool) -> Option<f64> {
    let i = if d > 0 { (0..n).find(|i| start(*i) > t && fits(*i)) } else { (0..n).rev().find(|i| start(*i) < t && fits(*i)) };
    i.map(start)
}

const EXT: [&str; 6] = ["srt", "vtt", "ass", "ssa", "sup", "idx"];

/// Файл с картинками вместо текста.
pub fn is_pics(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("sup") || e.eq_ignore_ascii_case("idx"))
}

pub fn is_subs(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| EXT.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Файлы субтитров рядом с видео: «Фильм.srt», «Фильм.ru.srt»...
pub fn near(video: &Path) -> Vec<(PathBuf, Label)> {
    beside(video, is_subs)
}

/// Файлы того же имени, что и видео; хвост имени подсказывает язык.
pub fn beside(video: &Path, fits: fn(&Path) -> bool) -> Vec<(PathBuf, Label)> {
    let (Some(dir), Some(stem)) = (video.parent(), video.file_stem()) else { return vec![] };
    let stem = stem.to_string_lossy().to_lowercase();
    let mut v: Vec<(PathBuf, Label)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| fits(p))
        .filter_map(|p| {
            let name = p.file_stem()?.to_string_lossy().into_owned();
            let tail = suffix(&name, &stem)?;
            Some((p, tail))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// Подпись по хвосту имени; None, если файл от другого видео («1» и «10»).
fn suffix(name: &str, stem: &str) -> Option<Label> {
    let low = name.to_lowercase();
    let tail = low.strip_prefix(stem)?;
    if tail.chars().next().is_some_and(char::is_alphanumeric) {
        return None;
    }
    let tail = tail.trim_matches(|c: char| !c.is_alphanumeric());
    // «ru», «ru.full», «forced.rus», «WEB-DL.ru»: язык стоит первым или последним, пометки не в счёт.
    let mut words: Vec<&str> = tail.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let mark = |w: &str| matches!(w, "full" | "forced" | "sdh" | "cc" | "default");
    let own = |w: &&str| !mark(w);
    let ends = [words.iter().position(own), words.iter().rposition(own)];
    let Some((at, lang)) = ends.into_iter().flatten().find_map(|i| Some((i, lang::track_no(words[i])?))) else {
        return Some(Label { near: true, text: tail.into(), ..Label::default() });
    };
    words.remove(at);
    // После языка «hi» значит не хинди, а субтитры для глухих.
    words.iter_mut().filter(|w| **w == "hi").for_each(|w| *w = "sdh");
    Some(Label { near: true, lang: Some(lang), text: words.join(" "), n: 0 })
}

/// UTF-8, UTF-16 или, если не подошло, старая кодировка Windows.
pub fn decode(b: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| String::from_utf16_lossy(&b[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect::<Vec<_>>());
    if b.starts_with(&[0xff, 0xfe]) {
        return wide(u16::from_le_bytes);
    }
    if b.starts_with(&[0xfe, 0xff]) {
        return wide(u16::from_be_bytes);
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.trim_start_matches('\u{feff}').into(),
        Err(_) => lang::old_text(b),
    }
}

/// Связь двух часов: время видео = время субтитров * k + сдвиг. Меряют её по двум местам (субтитры, видео).
pub fn line_up(a: (f64, f64), b: (f64, f64)) -> Option<(f64, f64)> {
    let k = (b.1 - a.1) / (b.0 - a.0);
    let shift = a.1 - a.0 * k;
    ((0.8..1.25).contains(&k) && shift.abs() <= 60.0).then_some((k, shift))
}

/// Тот же файл субтитров с другими временами; всё остальное остаётся как было.
pub fn retimed(s: &str, f: impl Fn(f64) -> f64) -> String {
    let ass = ass::is_ass(s);
    let f = |t: f64| f(t).max(0.0);
    let (mut out, mut from, mut to) = (String::with_capacity(s.len() + 64), 1, 2);
    for l in s.split_inclusive('\n') {
        if ass {
            let Some((k, v)) = l.split_once(':') else {
                out.push_str(l);
                continue;
            };
            if k.trim() == "Format" {
                let at = |n: &str| v.split(',').position(|x| x.trim().eq_ignore_ascii_case(n));
                if let (Some(a), Some(b)) = (at("start"), at("end")) {
                    (from, to) = (a, b);
                }
            }
            if !matches!(k.trim(), "Dialogue" | "Comment") {
                out.push_str(l);
                continue;
            }
            let new = v.splitn(from.max(to) + 2, ',').enumerate().map(|(i, x)| match ass::stamp(x) {
                // В ASS сотые доли, и до десяти часов одна цифра.
                Some(t) if i == from || i == to => {
                    let c = (f(t) * 100.0).round() as u64;
                    format!("{}:{:02}:{:02}.{:02}", c / 360_000, c / 6000 % 60, c / 100 % 60, c % 100)
                }
                _ => x.into(),
            });
            out += &format!("{k}:{}", new.collect::<Vec<_>>().join(","));
        } else if let Some((a, b)) = l.split_once("-->")
            && let (Some(x), Some(y)) = (stamp(a), stamp(b))
        {
            let dot = if a.contains(',') { ',' } else { '.' };
            let put = |t: f64| {
                let m = (f(t) * 1000.0).round() as u64;
                format!("{:02}:{:02}:{:02}{dot}{:03}", m / 3_600_000, m / 60_000 % 60, m / 1000 % 60, m % 1000)
            };
            let b = b.trim_start();
            // После времени бывают настройки места, за ними конец строки.
            let tail = &b[b.find(char::is_whitespace).unwrap_or(b.len())..];
            out += &format!("{} --> {}{tail}", put(x), put(y));
        } else {
            out.push_str(l);
        }
    }
    out
}

/// Сохраняет исправленные субтитры рядом с видео под новым именем: «Фильм.ru.sync.srt».
pub fn save_near(video: &Path, old: Option<&Path>, ext: &str, text: &str) -> Option<PathBuf> {
    use std::io::Write;
    let stem = video.file_stem()?.to_string_lossy().into_owned();
    let tail = old.and_then(|p| Some(p.file_stem()?.to_string_lossy().strip_prefix(&stem)?.to_string())).unwrap_or_default();
    for n in 1..100 {
        let p = video.with_file_name(format!("{stem}{tail}.sync{}.{ext}", if n == 1 { String::new() } else { n.to_string() }));
        // Чужой файл не трогаем: создаём только новый.
        match std::fs::File::create_new(&p) {
            Ok(mut f) => {
                if f.write_all(text.as_bytes()).is_ok() {
                    return Some(p);
                }
                drop(f);
                let _ = std::fs::remove_file(&p);
                return None;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(_) => return None,
        }
    }
    None
}

pub fn parse(s: &str) -> Vec<Cue> {
    let mut v = vec![];
    let mut it = s.lines().map(str::trim).peekable();
    while let Some(l) = it.next() {
        let Some((a, b)) = l.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (stamp(a), stamp(b)) else { continue };
        let mut text = String::new();
        while let Some(t) = it.next_if(|t| !t.is_empty() && !t.contains("-->")) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&clean(t));
        }
        let text = text.trim();
        if end > start && !text.is_empty() {
            v.push(Cue { start, end, text: text.into() });
        }
    }
    v.sort_by(|a, b| a.start.total_cmp(&b.start));
    v
}

/// «01:02:03,456» или «02:03.456»; после времени в VTT бывают настройки.
fn stamp(s: &str) -> Option<f64> {
    let s = s.split_whitespace().next()?.replace(',', ".");
    s.split(':').try_fold(0.0, |t, p| Some(t * 60.0 + p.parse::<f64>().ok()?))
}

/// Убирает теги <i> и {\an8}.
fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find(['<', '{']) {
        out.push_str(&rest[..i]);
        let t = &rest[i..];
        let tag = if t.starts_with('<') { t[1..].starts_with(|c: char| c == '/' || c.is_ascii_alphabetic()).then_some('>') } else { t.starts_with("{\\").then_some('}') };
        match tag.and_then(|c| t.find(c)) {
            Some(e) => rest = &t[e + 1..],
            None => {
                out.push_str(&t[..1]);
                rest = &t[1..];
            }
        }
    }
    out.push_str(rest);
    out.replace("\\h", " ").replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

/// Реплики на момент t; одновременные складываются.
pub fn at(cues: &[Cue], t: f64) -> String {
    let n = cues.partition_point(|c| c.start <= t);
    let v: Vec<&str> = cues[n.saturating_sub(16)..n].iter().filter(|c| t < c.end).map(|c| c.text.as_str()).collect();
    v.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_srt_and_vtt() {
        let v = parse("1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Привет</i>,\r\n{\\an8}мир 1 < 2\r\n\r\n2\r\n01:00:00,000 --> 01:00:01,000\r\nКонец\r\n");
        assert_eq!(v.len(), 2);
        assert_eq!(v[0], Cue { start: 1.5, end: 3.0, text: "Привет,\nмир 1 < 2".into() });
        assert_eq!(v[1].start, 3600.0);
        let v = parse("WEBVTT\n\n00:01.000 --> 00:02.000 line:90%\nA &amp; B\n\n00:01.500 --> 00:03.000\nC");
        assert_eq!((at(&v, 1.2), at(&v, 1.7), at(&v, 2.5), at(&v, 3.0)), ("A & B".into(), "A & B\nC".into(), "C".into(), String::new()));
        assert!(parse("мусор --> ещё\n\nтекст").is_empty());
    }
    #[test]
    fn reads_encodings() {
        assert_eq!(decode("\u{feff}Ёж".as_bytes()), "Ёж");
        assert_eq!(decode(&[0xcf, 0xf0, 0xe8, 0xb8]), "Приё");
        assert_eq!(decode(&[0xff, 0xfe, 0x16, 0x04]), "Ж");
    }
    #[test]
    fn lines_up_by_two_places() {
        // Субтитры от 25 кадров в секунду к фильму 23,976.
        let (k, b) = line_up((60.0, 63.5625), (6000.0, 6256.25)).unwrap();
        assert!((k - 25.0 / 24.0).abs() < 0.001 && (b - 1.0).abs() < 0.1, "{k} {b}");
        assert_eq!((line_up((1.0, 1.0), (1.0, 5.0)), line_up((10.0, 10.0), (20.0, 90.0))), (None, None));
        let srt = "1\r\n00:00:01,000 --> 00:00:02,500 X1:10\r\n<i>Да</i>\r\n\r\n2\r\n01:00:00,000 --> 01:00:01,000\r\nНет";
        assert_eq!(retimed(srt, |t| t * 2.0 - 3.0), "1\r\n00:00:00,000 --> 00:00:02,000 X1:10\r\n<i>Да</i>\r\n\r\n2\r\n01:59:57,000 --> 01:59:59,000\r\nНет");
        let ass = "[Script Info]\nTitle: a\n[Events]\nFormat: Layer, Start, End, Style, Text\nDialogue: 0,0:00:01.00,0:00:02.00,Default,Да, 0:00:01.00\nComment: 0,x,0:00:02.00,D,\n";
        assert_eq!(retimed(ass, |t| t + 0.5), ass.replace("0,0:00:01.00,0:00:02.00,Def", "0,0:00:01.50,0:00:02.50,Def").replace("x,0:00:02.00", "x,0:00:02.50"));
        assert_eq!(retimed("WEBVTT\n\n00:01.000 --> 00:02.000\nA\n", |t| t + 1.0), "WEBVTT\n\n00:00:02.000 --> 00:00:03.000\nA\n");
    }
    #[test]
    fn walks_lines() {
        let l = Lines::parse("1\n00:00:01,000 --> 00:00:02,000\nа\nб\n\n2\n00:00:03,000 --> 00:00:04,000\nв\n".into());
        assert_eq!((l.near(0.0, 1), l.near(1.0, 1), l.near(3.0, 1), l.near(3.5, -1), l.near(1.0, -1)), (Some(1.0), Some(3.0), None, Some(3.0), None));
        assert_eq!(l.all(), [(1.0, "а б".to_string()), (3.0, "в".to_string())]);
    }
    #[test]
    fn matches_names() {
        let show = |name| suffix(name, "фильм").map(|l| l.to_string());
        assert_eq!(show("Фильм").as_deref(), Some("From file"));
        assert_eq!(show("Фильм.RU").as_deref(), Some("From file · Russian"));
        assert_eq!(show("Фильм.режиссёр").as_deref(), Some("From file · режиссёр"));
        for (name, want) in [
            ("Фильм.ru.full", "From file · Russian · full"),
            ("Фильм.RU.Forced", "From file · Russian · forced"),
            ("Фильм.forced.rus", "From file · Russian · forced"),
            ("Фильм.en.hi", "From file · English · sdh"),
            ("Фильм.hi", "From file · Hindi"),
            ("Фильм.hi.sdh", "From file · Hindi · sdh"),
            ("Фильм [WEB-DL] (Russian)", "From file · Russian · web dl"),
            ("Фильм.zh-Hans.default", "From file · Chinese · hans default"),
            ("Фильм.full", "From file · full"),
        ] {
            assert_eq!(show(name).as_deref(), Some(want));
        }
        assert_eq!(suffix("10", "1"), None);
    }
}
