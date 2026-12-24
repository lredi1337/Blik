//! Сериалы: что выбрано для каждого, заставки и титры, переход к следующей серии.
//! Записи лежат в blik-series.txt рядом с плеером: сериал в строке, новые сверху.

use super::*;

/// Больше сериалов не помним.
const MOST: usize = 200;

/// Что запомнено про сериал.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Series {
    pub audio: Option<Label>,
    /// Some(None): субтитры выключены.
    pub sub: Option<Option<Label>>,
    pub sub2: Option<Label>,
    pub rate: Option<usize>,
    pub shift: [f64; 2],
    /// Во сколько раз растянуты субтитры.
    pub stretch: Option<f64>,
    /// Заставка: начало и, если уже отмечен, конец.
    pub intro: Option<(f64, Option<f64>)>,
    /// Сколько секунд до конца файла начинаются титры.
    pub outro: Option<f64>,
}

/// Кусок серии, который можно пропустить.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skip {
    pub from: f64,
    pub to: f64,
    /// Титры, а не заставка.
    pub end: bool,
}

/// Следующая серия, до которой идёт отсчёт.
pub struct Coming {
    pub path: PathBuf,
    pub at: Instant,
    /// Сколько всего ждём.
    pub wait: f32,
}

/// Имя сериала по имени файла: всё до номера серии, числа заменены на «#».
/// Короткого имени вроде «01» мало, тогда добавляем папку. None: номера нет, это не серия.
pub fn key(p: &Path) -> Option<String> {
    let name = p.file_stem()?.to_string_lossy().to_lowercase();
    let c: Vec<char> = name.chars().collect();
    let at = episode(&c)?;
    let mut s = String::new();
    for (i, x) in c[..at].iter().enumerate() {
        match x {
            // Год и номер сезона у серий одного сезона общие, а сезоны хотим держать вместе.
            '0'..='9' if i > 0 && c[i - 1].is_ascii_digit() => {}
            '0'..='9' => s.push('#'),
            '.' | '_' | '-' | ' ' | '\t' => {
                if !s.ends_with(' ') {
                    s.push(' ');
                }
            }
            x => s.push(*x),
        }
    }
    let s = s.trim().to_string();
    if s.chars().filter(|c| c.is_alphabetic()).count() >= 3 {
        return Some(s);
    }
    Some(format!("{}\\{s}", p.parent()?.to_string_lossy().to_lowercase()))
}

/// Где в имени начинается номер серии.
fn episode(c: &[char]) -> Option<usize> {
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let runs: Vec<(usize, usize)> = (0..c.len())
        .filter(|i| digit(*i) && (*i == 0 || !digit(i - 1)))
        .map(|i| (i, (i..c.len()).find(|k| !digit(*k)).unwrap_or(c.len())))
        .collect();
    let before = |i: usize, w: &str| {
        let head: String = c[..i].iter().collect();
        head.trim_end_matches([' ', '.', '_', '-']).ends_with(w)
    };
    // s01e05, 1x05, «серия 5», «ep 5».
    let marked = runs.iter().find(|(a, b)| {
        let e = *a > 0 && c[a - 1] == 'e' && *a > 1 && digit(a - 2);
        let x = *a > 1 && c[a - 1] == 'x' && digit(a - 2) && b - a == 2;
        e || x || ["серия", "episode", "ep", "эпизод", "выпуск"].iter().any(|w| before(*a, w))
    });
    // Иначе первое короткое число, которое стоит отдельно: год, 1080p, x264 и 5.1 не подходят.
    let alone = || {
        runs.iter().find(|(a, b)| {
            let next = c.get(*b);
            let left = *a == 0 || !c[a - 1].is_alphanumeric();
            let right = next.is_none_or(|x| !x.is_alphanumeric()) || (next == Some(&'v') && digit(b + 1));
            let tail = b - a == 1 && *a > 1 && c[a - 1] == '.' && digit(a - 2);
            b - a <= 3 && left && right && !tail && !(next == Some(&'.') && digit(b + 1) && !digit(b + 2))
        })
    };
    // У «Show 2 - 05» и «S2 - 05» номер серии идёт после тире.
    let dash = || runs.iter().find(|(a, b)| *a > 2 && c[a - 1] == ' ' && matches!(c[a - 2], '-' | '–') && b - a <= 4);
    marked.or_else(dash).or_else(alone).map(|r| r.0)
}

fn file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-series.txt"))
}

pub fn forget() {
    if let Some(p) = file().filter(|p| p.exists()) {
        let _ = std::fs::write(p, "");
    }
}

fn put_label(l: &Label) -> String {
    // Табуляция и «|» разделяют поля.
    let text = l.text.replace(['\t', '\n', '\r', '|'], " ");
    format!("{}|{}|{}|{text}", l.near as u8, l.lang.map_or("", lang::track_code), l.n)
}

fn get_label(s: &str) -> Option<Label> {
    let mut p = s.splitn(4, '|');
    let near = p.next()? == "1";
    let lang = lang::track_no(p.next()?).filter(|_| s.split('|').nth(1) != Some(""));
    Some(Label { near, lang, n: p.next()?.parse().ok()?, text: p.next()?.into() })
}

impl Series {
    fn line(&self, key: &str) -> String {
        let mut s = key.replace(['\t', '\n', '\r'], " ");
        let mut put = |k: &str, v: String| s += &format!("\t{k}={v}");
        if let Some(l) = &self.audio {
            put("audio", put_label(l));
        }
        if let Some(l) = &self.sub {
            put("subs", l.as_ref().map_or("off".into(), put_label));
        }
        if let Some(l) = &self.sub2 {
            put("subs2", put_label(l));
        }
        if let Some(r) = self.rate {
            put("speed", SPEEDS[r].to_string());
        }
        for (k, v) in ["sound_shift", "sub_shift"].iter().zip(self.shift) {
            if v != 0.0 {
                put(k, format!("{v:.2}"));
            }
        }
        if let Some(k) = self.stretch {
            put("sub_speed", format!("{k:.7}"));
        }
        if let Some((a, b)) = self.intro {
            put("intro", format!("{a:.1} {}", b.map_or(String::new(), |b| format!("{b:.1}"))).trim().into());
        }
        if let Some(t) = self.outro {
            put("outro", format!("{t:.1}"));
        }
        s
    }

    fn parse(line: &str) -> Series {
        let mut s = Series::default();
        let time = |v: &str| v.parse::<f64>().ok().filter(|v| v.is_finite());
        for (k, v) in line.split('\t').skip(1).filter_map(|p| p.split_once('=')) {
            match k {
                "audio" => s.audio = get_label(v),
                "subs" => s.sub = if v == "off" { Some(None) } else { get_label(v).map(Some) },
                "subs2" => s.sub2 = get_label(v),
                "speed" => s.rate = v.parse().ok().and_then(|v: f64| SPEEDS.iter().position(|x| *x == v)),
                "sound_shift" => s.shift[0] = time(v).unwrap_or(0.0).clamp(-5.0, 5.0),
                "sub_shift" => s.shift[1] = time(v).unwrap_or(0.0).clamp(-60.0, 60.0),
                "sub_speed" => s.stretch = time(v).filter(|k| (0.8..1.25).contains(k)),
                "intro" => {
                    let mut t = v.split(' ').map(time);
                    s.intro = t.next().flatten().map(|a| (a, t.next().flatten().filter(|b| *b > a)));
                }
                "outro" => s.outro = time(v).filter(|t| *t > 0.0),
                _ => {}
            }
        }
        s
    }
}

fn load(key: &str) -> Option<Series> {
    let s = std::fs::read_to_string(file()?).ok()?;
    s.lines().find(|l| l.split('\t').next() == Some(key)).map(Series::parse)
}

fn with_line(old: &str, key: &str, s: &Series) -> String {
    let rest = old.lines().filter(|l| !l.is_empty() && l.split('\t').next() != Some(key)).map(str::to_string);
    let first = (*s != Series::default()).then(|| s.line(key));
    first.into_iter().chain(rest).take(MOST).map(|l| l + "\n").collect()
}

fn save(key: &str, s: &Series) {
    let Some(file) = file() else { return };
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let new = with_line(&old, key, s);
    if new != old {
        files::put(&file, &new);
    }
}

/// Заставка и титры по названиям глав.
fn by_chapters(all: &[(f64, String)], d: f64) -> Vec<Skip> {
    let words: Vec<Vec<String>> = all.iter().map(|c| c.1.to_lowercase().split(|c: char| !c.is_alphanumeric()).map(str::to_string).collect()).collect();
    let has = |i: usize, list: &[&str]| words[i].iter().any(|w| list.contains(&w.as_str()));
    // Просто «Intro» бывает и сценой до заставки: верим ему, если нет настоящей заставки.
    let exact = ["op", "opening", "опенинг", "заставка", "op1", "op2"];
    let loose = ["intro", "вступление", "интро"];
    let last = ["ed", "ending", "outro", "credits", "эндинг", "титры", "closing", "ed1", "ed2"];
    let any = (0..all.len()).any(|i| has(i, &exact));
    let mut v = vec![];
    for i in 0..all.len() {
        let (from, to) = (all[i].0, all.get(i + 1).map_or(d, |c| c.0));
        // «Opening credits» это заставка.
        let start = has(i, &exact) || (!any && has(i, &loose));
        let end = !start && has(i, &last);
        // Слишком короткое и слишком длинное заставкой не бывает.
        if (start || end) && to - from >= 15.0 && to - from <= if end { 900.0 } else { 240.0 } && (start == (from < d / 2.0)) {
            v.push(Skip { from, to, end });
        }
    }
    v
}

impl App {
    /// Готовит выбор для файла p: берёт запомненный для сериала или убирает чужой.
    pub(super) fn recall_series(&mut self, p: &Path) {
        self.coming = None;
        (self.skips, self.skip_now, self.skipped) = (vec![], None, vec![]);
        let key = key(p).filter(|_| self.opts[set::SERIES] == 1 && files::kind(p) == Some(Kind::Video));
        if key == self.series_key {
            return;
        }
        // Выбор прошлого сериала к другим файлам не относится.
        if self.series != Series::default() {
            (self.want_audio, self.want_sub, self.want_sub2) = (None, None, None);
            if self.series.rate.is_some() {
                self.rate = 2;
            }
        }
        self.series = key.as_deref().and_then(load).unwrap_or_default();
        self.series_key = key;
        let s = &self.series;
        if s.audio.is_some() {
            self.want_audio = s.audio.clone();
        }
        if s.sub.is_some() {
            self.want_sub = s.sub.clone();
        }
        if s.sub2.is_some() {
            self.want_sub2 = s.sub2.clone();
        }
        if let Some(r) = s.rate {
            self.rate = r;
        }
        if s.shift != [0.0; 2] {
            self.shift = s.shift;
        }
        if s.stretch.is_some() {
            self.stretch = s.stretch;
        }
    }

    /// Человек что-то поменял: запоминаем для сериала.
    pub(super) fn note_series(&mut self, f: impl FnOnce(&mut Series)) {
        let Some(key) = &self.series_key else { return };
        let old = self.series.clone();
        f(&mut self.series);
        if self.series != old {
            save(key, &self.series);
        }
    }

    /// Забывает всё о сериалах вместе с историей.
    pub(super) fn forget_series(&mut self) {
        forget();
        self.series = Series::default();
        self.find_skips();
    }

    /// Находит, что в этом файле можно пропустить.
    pub(super) fn find_skips(&mut self) {
        self.find_dark();
        let d = self.duration();
        self.skips.clear();
        if self.kind != Kind::Video || d < LONG || self.opts[set::PART] == 0 {
            return self.arm_skip();
        }
        // Отмеченное руками важнее глав.
        let own = [
            self.series.intro.and_then(|(a, b)| Some(Skip { from: a, to: b.filter(|b| *b < d)?, end: false })),
            self.series.outro.filter(|t| *t < d).map(|t| Skip { from: d - t, to: d, end: true }),
        ];
        let found = by_chapters(self.chapters(), d);
        self.skips = own.into_iter().flatten().collect();
        for s in found {
            if !self.skips.iter().any(|o| o.end == s.end && own.contains(&Some(*o))) {
                self.skips.push(s);
            }
        }
        self.arm_skip();
    }

    /// Дважды в секунду смотрим, не началась ли заставка. Нет заставок, нет и таймера.
    pub(super) fn arm_skip(&mut self) {
        let on = !(self.skips.is_empty() && self.dark.is_empty()) && self.playing && !self.away;
        if on != self.skip_timer {
            self.skip_timer = on;
            unsafe {
                if on {
                    SetTimer(Some(self.hwnd), T_SKIP, 500, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_SKIP);
                }
            }
        }
    }

    pub(super) fn check_skip(&mut self) {
        self.arm_skip();
        if !self.ready || self.seek_to.is_some() {
            return;
        }
        self.check_dark();
        let t = self.pos();
        // У самого конца предлагать уже нечего.
        let now = self.skips.iter().find(|s| t >= s.from - 0.05 && t < s.to - 1.0).copied();
        if now.map(|s| s.from) != self.skip_now.map(|s| s.0.from) {
            self.skip_now = now.map(|s| (s, Instant::now()));
            self.dirty = true;
            if let Some(s) = now
                && self.opts[set::PART] == 2
                && self.playing
                && !self.skipped.contains(&s.from)
                // Перемотали в середину заставки: значит, хотят её видеть.
                && t < s.from + 2.0
            {
                self.skipped.push(s.from);
                self.skip_part();
            }
        }
        // Кнопка сама гаснет.
        if self.skip_now.is_some() && !self.skip_shown() && self.alpha == 0.0 {
            self.dirty = true;
        }
    }

    /// Видна ли кнопка пропуска без панели управления.
    pub fn skip_shown(&self) -> bool {
        self.skip_now.is_some_and(|s| s.1.elapsed().as_secs() < 8) && self.settings.is_none() && self.coming.is_none()
    }

    /// Пропускает заставку; титры в конце сразу ведут к следующей серии.
    pub(super) fn skip_part(&mut self) {
        let Some((s, _)) = self.skip_now.take() else { return };
        let next = self.next_episode();
        if s.end && s.to > self.duration() - 30.0 {
            if let Some(n) = next {
                self.ended = true;
                self.open(&n);
                return self.say(tr("next_ep"));
            }
            return self.jump(self.duration() - 0.5);
        }
        self.jump(s.to);
        self.say(tr("skipped"));
    }

    /// Следующая серия, если она лежит в папке.
    pub fn next_episode(&self) -> Option<PathBuf> {
        let n = self.next_video()?;
        files::is_next_episode(self.path.as_ref()?, &n).then_some(n)
    }

    /// Серия кончилась: начинает отсчёт до следующей.
    pub(super) fn await_next(&mut self, n: PathBuf) {
        let wait = match self.opts[set::NEXT] {
            1 => 5.0,
            2 => 10.0,
            _ => {
                self.open(&n);
                return self.say(tr("next_ep"));
            }
        };
        self.coming = Some(Coming { path: n, at: Instant::now() + Duration::from_secs_f32(wait), wait });
        self.rest();
        self.playing = false;
        unsafe { SetTimer(Some(self.hwnd), T_NEXT, 200, None) };
        self.dirty = true;
    }

    pub(super) fn check_next(&mut self) {
        match &self.coming {
            Some(c) if Instant::now() < c.at => self.dirty = true,
            _ => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_NEXT);
                }
                self.go_next();
            }
        }
    }

    pub(super) fn go_next(&mut self) {
        if let Some(c) = self.coming.take() {
            self.open(&c.path);
        }
    }

    pub(super) fn cancel_next(&mut self) -> bool {
        self.dirty = true;
        self.coming.take().is_some()
    }

    /// Пункты меню про заставку и титры этого сериала.
    pub(super) fn part_items(&self) -> Vec<Cmd> {
        if self.series_key.is_none() || self.duration() < LONG || self.opts[set::PART] == 0 {
            return vec![];
        }
        vec![Cmd::Intro, Cmd::Outro]
    }

    pub fn part_name(&self, c: Cmd) -> &'static str {
        match (c, self.series.intro, self.series.outro) {
            (Cmd::Intro, None, _) => tr("op_from"),
            (Cmd::Intro, Some((_, None)), _) => tr("op_to"),
            (Cmd::Intro, ..) => tr("op_del"),
            (_, _, None) => tr("ed_from"),
            _ => tr("ed_del"),
        }
    }

    pub(super) fn mark_part(&mut self, c: Cmd) {
        let (t, d) = (self.pos(), self.duration());
        let mut said = "part_saved";
        self.note_series(|s| match (c, s.intro) {
            (Cmd::Intro, None) => (s.intro, said) = (Some((t, None)), "op_to_h"),
            (Cmd::Intro, Some((a, None))) if (t - a).abs() >= 5.0 => s.intro = Some((a.min(t), Some(a.max(t)))),
            // Нажали дважды на одном месте.
            (Cmd::Intro, Some((_, None))) => said = "ab_short",
            (Cmd::Intro, _) => (s.intro, said) = (None, "part_gone"),
            _ if s.outro.is_some() => (s.outro, said) = (None, "part_gone"),
            _ => s.outro = Some(d - t),
        });
        self.find_skips();
        // Только что отмеченное сразу не пропускаем.
        self.skipped = self.skips.iter().map(|s| s.from).collect();
        self.say(tr(said));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_series() {
        let k = |s: &str| key(Path::new(&format!("C:\\Видео\\{s}.mkv")));
        let same = |a: &str, b: &str| assert_eq!((k(a).is_some(), k(a)), (true, k(b)), "{a} / {b}");
        same("Show.S01E05.1080p.WEB-DL", "Show.S02E11.The.Title.720p");
        same("[Group] Anime 2 - 05 [1080p][AABBCCDD]", "[Group] Anime 2 - 11v2 [1080p][00112233]");
        same("Аниме - 01 (1080p) x264", "Аниме - 12 (1080p) x264");
        same("Сериал 1 серия", "Сериал 2 серия");
        same("show 1x05 name", "show 2x01 other");
        same("01", "02");
        same("01. Начало", "12. Конец");
        assert_ne!(k("Show.S01E05"), k("Other.S01E05"));
        assert_ne!(key(Path::new("C:\\а\\01.mkv")), key(Path::new("C:\\б\\01.mkv")));
        assert_eq!((k("Film.2019.1080p.x264"), k("Просто фильм"), k("Film 5.1 sound")), (None, None, None));
    }

    #[test]
    fn keeps_choices() {
        let l = |lang: Option<usize>, text: &str| Label { near: false, lang, text: text.into(), n: 2 };
        let s = Series {
            audio: Some(l(lang::track_no("ru"), "Ani|DUB")),
            sub: Some(None),
            sub2: Some(l(None, "")),
            rate: Some(3),
            shift: [0.05, -1.3],
            stretch: Some(1.0427083),
            intro: Some((90.5, Some(180.0))),
            outro: Some(95.0),
        };
        let got = Series::parse(&s.line("шоу"));
        assert_eq!(got.audio, Some(l(lang::track_no("ru"), "Ani DUB")));
        assert_eq!(Series { audio: s.audio.clone(), ..got }, s);
        let one = with_line("", "а", &s);
        let two = with_line(&one, "б", &s);
        assert_eq!((two.lines().count(), two.starts_with('б')), (2, true));
        assert_eq!(with_line(&two, "б", &Series::default()), one);
        for bad in ["", "x", "x\taudio=", "x\taudio=1|zz", "x\tintro=5 1\tspeed=9\toutro=-1\tsub_shift=1e99"] {
            Series::parse(bad);
        }
    }

    #[test]
    fn finds_openings() {
        let c = |v: &[(f64, &str)]| v.iter().map(|c| (c.0, c.1.to_string())).collect::<Vec<_>>();
        let all = c(&[(0.0, "Intro"), (60.0, "OP"), (150.0, "Part A"), (700.0, "Part B"), (1300.0, "Ending"), (1390.0, "Preview")]);
        let v = by_chapters(&all, 1420.0);
        assert_eq!(v, [Skip { from: 60.0, to: 150.0, end: false }, Skip { from: 1300.0, to: 1390.0, end: true }]);
        assert_eq!(by_chapters(&c(&[(0.0, "Intro"), (90.0, "1"), (1300.0, "End Credits")]), 1400.0).len(), 2);
        assert!(by_chapters(&c(&[(0.0, "Chapter 1"), (90.0, "The editor"), (1300.0, "Opened")]), 1400.0).is_empty());
    }
}
