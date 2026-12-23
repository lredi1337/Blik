//! Настройки: что можно менять, какие есть варианты и как они разложены по разделам.
//! Поведение лежит в app.rs, отрисовка в ui.rs.

use crate::keys;
use crate::lang::{self, tr, trf};

pub struct Opt {
    /// Имя в blik.ini.
    pub key: &'static str,
    /// Имена надписей, см. lang.rs.
    pub name: &'static str,
    pub hint: &'static str,
    /// Пусто: обычный выключатель.
    pub vals: &'static [&'static str],
    pub def: u8,
}

impl Opt {
    pub fn count(&self) -> u8 {
        if self.vals.is_empty() { 2 } else { self.vals.len() as u8 }
    }
}

const fn opt(key: &'static str, name: &'static str, hint: &'static str, vals: &'static [&'static str], def: u8) -> Opt {
    Opt { key, name, hint, vals, def }
}

pub const RESUME: usize = 0;
pub const NEXT: usize = 1;
pub const CROP: usize = 2;
pub const ARROWS: usize = 3;
pub const SKIP: usize = 4;
pub const BOOST: usize = 5;
pub const LANG: usize = 6;
pub const SUBS: usize = 7;
pub const SUB_SIZE: usize = 8;
pub const SUB_BACK: usize = 9;
pub const HIDE: usize = 10;
pub const ONE_WINDOW: usize = 11;
pub const WHEEL: usize = 12;
pub const PRELOAD: usize = 13;
pub const SUB_LOOK: usize = 14;
pub const PREVIEW: usize = 15;
pub const RECENT: usize = 16;
pub const LEFT: usize = 17;

pub const OPTS: [Opt; 18] = [
    opt("resume", "o_resume", "o_resume_h", &[], 1),
    opt("next", "o_next", "o_next_h", &[], 1),
    opt("crop", "o_crop", "o_crop_h", &["off", "crop_some", "crop_fill"], 0),
    opt("arrows", "o_arrows", "o_arrows_h", &["3 s", "5 s", "10 s", "30 s"], 1),
    opt("skip", "o_skip", "o_skip_h", &["5 s", "10 s", "15 s", "30 s"], 1),
    opt("boost", "o_boost", "o_boost_h", &[], 1),
    opt("lang", "o_lang", "o_lang_h", &VOICES, 0),
    opt("subs", "o_subs", "o_subs_h", &SUB_LANGS, 0),
    opt("sub_size", "o_sub_size", "", &["75%", "100%", "125%", "150%", "200%"], 1),
    opt("sub_back", "o_sub_back", "o_sub_back_h", &[], 0),
    opt("hide", "o_hide", "o_hide_h", &["1 s", "2 s", "4 s", "8 s"], 1),
    opt("one_window", "o_one_window", "o_one_window_h", &[], 1),
    opt("wheel", "o_wheel", "o_wheel_h", &["zoom", "flip"], 0),
    opt("preload", "o_preload", "o_preload_h", &[], 1),
    opt("sub_look", "o_sub_look", "o_sub_look_h", &["as_file", "plain"], 0),
    opt("preview", "o_preview", "o_preview_h", &[], 1),
    opt("recent", "o_recent", "o_recent_h", &[], 1),
    opt("left", "o_left", "o_left_h", &[], 0),
];

pub const SUB_SCALE: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];
pub const HIDE_MS: [u64; 4] = [1000, 2200, 4000, 8000];
pub const ARROW_S: [f64; 4] = [3.0, 5.0, 10.0, 30.0];
pub const SKIP_S: [f64; 4] = [5.0, 10.0, 15.0, 30.0];
/// Языки озвучки и субтитров. Порядок не меняем: в blik.ini записан номер.
const VOICES: [&str; 25] = [
    "as_file", "@ru", "@en", "@ja", "@uk", "@be", "@kk", "@ko", "@zh", "@de", "@fr", "@es", "@it", "@pt", "@pl", "@tr", "@nl", "@cs", "@ro", "@id", "@vi", "@hi", "@ar", "@sv", "@hu",
];
pub const NO_SUBS: u8 = 3;
/// То же для субтитров, но третий вариант: никакие.
const SUB_LANGS: [&str; 26] = {
    let mut v = ["near_file"; 26];
    let mut i = 1;
    while i < v.len() {
        v[i] = if i < NO_SUBS as usize { VOICES[i] } else { VOICES[i - 1] };
        i += 1;
    }
    v[NO_SUBS as usize] = "never";
    v
};

/// Вариант настройки словами: имя надписи, «@код» языка, «5 s» или готовый текст.
pub fn value(v: &'static str) -> String {
    if let Some(l) = v.strip_prefix('@') {
        return lang::track(l).unwrap_or(l).into();
    }
    if let Some(n) = v.strip_suffix(" s") {
        return trf("sec", &[&n]);
    }
    tr(v).into()
}

pub type Opts = [u8; OPTS.len()];

pub fn defaults() -> Opts {
    std::array::from_fn(|i| OPTS[i].def)
}

/// То, что меняют кнопками «−» и «+».
pub const SOUND_SHIFT: u8 = 0;
pub const SUB_SHIFT: u8 = 1;
pub const SPEED: u8 = 2;
pub const SIZE: u8 = 3;
pub const SLEEP: u8 = 4;

/// Таймер сна: 0 выключен, дальше минуты из списка, последний вариант ждёт конца файла.
pub const SLEEP_MIN: [u64; 6] = [15, 30, 45, 60, 90, 120];
pub const SLEEP_END: usize = SLEEP_MIN.len() + 1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Job {
    /// Открыть в Windows выбор программ по умолчанию.
    Assoc,
    Forget,
    Reset,
    /// Вернуть прежние горячие клавиши.
    Keys,
}

/// Строка окна настроек.
#[derive(Clone, Copy, PartialEq)]
pub enum Line {
    Opt(usize),
    /// Действует только сейчас и не запоминается.
    Now(u8),
    /// Куда выводить звук.
    Device,
    Loop,
    Top,
    Stats,
    Do(Job),
    /// Клавиша, которую можно сменить: номер в keys::BINDS.
    Bind(u8),
    /// Постоянная клавиша.
    Key(&'static str, &'static str),
    /// Язык плеера: 0 как в Windows, дальше номер в lang::ALL плюс один.
    Lang(u8),
    Version,
    Ffmpeg,
}

pub struct Tab {
    pub name: &'static str,
    pub icon: &'static str,
    pub lines: &'static [Line],
}

/// Клавиши, которые работают всегда, если их не заняли своим.
const FIXED: [Line; 5] = [
    Line::Key("Enter,  F11", "k_full"),
    Line::Key("Ctrl+←  Ctrl+→", "fx_files"),
    Line::Key("+  −", "fx_zoom"),
    Line::Key("Ctrl+O", "open"),
    Line::Key("Esc", "fx_esc"),
];
const KEY_LINES: [Line; keys::N + FIXED.len()] = {
    let mut v = [Line::Bind(0); keys::N + FIXED.len()];
    let mut i = 0;
    while i < v.len() {
        v[i] = if i < keys::N { Line::Bind(i as u8) } else { FIXED[i - keys::N] };
        i += 1;
    }
    v
};

const LANG_LINES: [Line; lang::N + 1] = {
    let mut v = [Line::Lang(0); lang::N + 1];
    let mut i = 0;
    while i < v.len() {
        v[i] = Line::Lang(i as u8);
        i += 1;
    }
    v
};

pub const KEYS: u8 = 3;
pub const LANGUAGE: u8 = 4;
pub const TABS: [Tab; 6] = [
    Tab {
        name: "tab_view",
        icon: "\u{E714}",
        lines: &[Line::Opt(RESUME), Line::Opt(NEXT), Line::Opt(CROP), Line::Opt(PREVIEW), Line::Opt(ARROWS), Line::Opt(SKIP), Line::Now(SPEED), Line::Loop, Line::Now(SLEEP)],
    },
    Tab {
        name: "tab_sound",
        icon: "\u{E767}",
        lines: &[
            Line::Device,
            Line::Opt(LANG),
            Line::Opt(BOOST),
            Line::Now(SOUND_SHIFT),
            Line::Opt(SUBS),
            Line::Opt(SUB_LOOK),
            Line::Opt(SUB_SIZE),
            Line::Opt(SUB_BACK),
            Line::Now(SUB_SHIFT),
        ],
    },
    Tab {
        name: "tab_window",
        icon: "\u{E8B9}",
        lines: &[Line::Top, Line::Stats, Line::Opt(HIDE), Line::Opt(LEFT), Line::Opt(ONE_WINDOW), Line::Opt(RECENT), Line::Opt(WHEEL), Line::Opt(PRELOAD)],
    },
    Tab {
        name: "tab_keys",
        icon: "\u{E765}",
        lines: &KEY_LINES,
    },
    Tab {
        name: "tab_lang",
        icon: "\u{E774}",
        lines: &LANG_LINES,
    },
    Tab {
        name: "tab_about",
        icon: "\u{E946}",
        lines: &[Line::Version, Line::Ffmpeg, Line::Do(Job::Assoc), Line::Do(Job::Forget), Line::Do(Job::Keys), Line::Do(Job::Reset)],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn options_are_sane() {
        for (i, o) in OPTS.iter().enumerate() {
            assert!(o.def < o.count(), "{}", o.key);
            assert!(OPTS.iter().filter(|x| x.key == o.key).count() == 1, "{}", o.key);
            let shown = TABS.iter().flat_map(|t| t.lines).filter(|l| **l == Line::Opt(i)).count();
            assert_eq!(shown, 1, "{} есть в окне ровно один раз", o.key);
        }
        assert_eq!(OPTS[SUB_SIZE].vals.len(), SUB_SCALE.len());
        assert_eq!(OPTS[HIDE].vals.len(), HIDE_MS.len());
        assert_eq!(OPTS[ARROWS].vals.len(), ARROW_S.len());
        assert_eq!(OPTS[SKIP].vals.len(), SKIP_S.len());
        // Старые номера в blik.ini значат то же, что раньше.
        assert_eq!((OPTS[LANG].vals[3], OPTS[SUBS].vals[2], OPTS[SUBS].vals[3], OPTS[SUBS].vals[4]), ("@ja", "@en", "never", "@ja"));
        assert_eq!(OPTS[SUBS].vals[25], OPTS[LANG].vals[24]);
        assert!(OPTS[LANG].vals[1..].iter().all(|l| lang::track(&l[1..]).is_some()));
        assert_eq!(TABS[LANGUAGE as usize].lines.len(), lang::N + 1);
    }
}
