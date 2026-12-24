//! Настройки: что можно менять, какие есть варианты и как они разложены по разделам.
//! Поведение лежит в app.rs, отрисовка в ui.rs.

use crate::keys;
use crate::lang::{self, tr, trf};

#[derive(Clone, Copy)]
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
pub const QUALITY: usize = 18;
pub const ASPECT: usize = 19;
pub const BRIGHT: usize = 20;
pub const CONTRAST: usize = 21;
pub const SATUR: usize = 22;
pub const GAMMA: usize = 23;
pub const SHARP: usize = 24;
pub const SUB_POS: usize = 25;
pub const SUB_EDGE: usize = 26;
pub const SUB_ALPHA: usize = 27;
pub const SERIES: usize = 28;
pub const PART: usize = 29;
pub const EVEN: usize = 30;
pub const NIGHT: usize = 31;
pub const VOICE: usize = 32;
pub const WAYS: usize = 33;
/// Держать кнопку на видео, чтобы ускорить.
pub const HOLD: usize = 34;
/// Средняя кнопка, боковые кнопки, колесо на видео.
pub const MIDDLE: usize = 35;
pub const SIDE: usize = 36;
pub const WHEEL_V: usize = 37;
/// Показывать себя в системной панели медиа.
pub const PANEL: usize = 38;
/// Чем менять размер видео, что делать с чересстрочным, как показывать HDR.
pub const SCALE: usize = 39;
pub const FIELDS: usize = 40;
pub const HDR: usize = 41;
/// Какой набор эквалайзера включён; монопольный вывод звука.
pub const EQ: usize = 42;
pub const ALONE: usize = 43;
/// Что сделать, когда всё доиграло; пропускать ли чёрные участки.
pub const AFTER: usize = 44;
pub const DARK: usize = 45;
/// Свои наборы: полосы первого, второго и третьего подряд.
pub const MY: usize = 46;
pub const OWN: usize = 3;

pub const BANDS: usize = crate::fx::BANDS.len();
/// Готовые наборы, дБ от 31 Гц до 16 кГц; за ними в списке идут свои.
const CURVES: [[i8; BANDS]; 6] = [
    [0; BANDS],
    [6, 5, 4, 2, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 0, 0, 1, 3, 5, 6],
    [-4, -3, -1, 1, 3, 4, 4, 2, 0, -2],
    [5, 4, 2, -1, -2, 0, 2, 3, 4, 4],
    [2, 2, 1, 0, 0, 0, -1, -3, -4, -5],
];

/// Включённая кривая, в номерах из DBS.
pub fn curve(o: &Opts) -> [u8; BANDS] {
    let n = o[EQ] as usize;
    match n.checked_sub(CURVES.len()) {
        Some(k) => std::array::from_fn(|i| o[MY + k * BANDS + i]),
        None => CURVES[n].map(|db| (db + 12) as u8),
    }
}

/// Меняет полосу. Готовый набор сначала переезжает в свободный свой; false: свободных нет.
pub fn bend(o: &mut Opts, band: usize, d: i32) -> bool {
    let n = o[EQ] as usize;
    let k = match n.checked_sub(CURVES.len()) {
        Some(k) => k,
        None => {
            let Some(k) = (0..OWN).find(|k| o[MY + k * BANDS..][..BANDS].iter().all(|v| *v == ZERO)) else { return false };
            let c = curve(o);
            o[MY + k * BANDS..][..BANDS].copy_from_slice(&c);
            o[EQ] = (CURVES.len() + k) as u8;
            k
        }
    };
    let v = &mut o[MY + k * BANDS + band];
    *v = (*v as i32 + d).clamp(0, DBS.len() as i32 - 1) as u8;
    true
}

/// Прежний эквалайзер из пяти полос: каждая была шириной с две нынешние.
pub fn old_band(o: &mut Opts, n: usize, v: u8) {
    if v != 4 && v < 9 {
        o[EQ] = CURVES.len() as u8;
        o[MY + n * 2..][..2].fill(v * 3);
    }
}

/// Пропорции кадра для ASPECT; 0: как в файле.
pub const ASPECTS: [f32; 5] = [0.0, 4.0 / 3.0, 16.0 / 9.0, 1.85, 2.35];
/// Полосы эквалайзера, дБ; ноль посередине.
const DBS: [&str; 25] = ["-12", "-11", "-10", "-9", "-8", "-7", "-6", "-5", "-4", "-3", "-2", "-1", "0", "+1", "+2", "+3", "+4", "+5", "+6", "+7", "+8", "+9", "+10", "+11", "+12"];
const ZERO: u8 = 12;
pub fn eq_db(v: u8) -> f32 {
    v as f32 - 12.0
}
const STEPS: [&str; 11] = ["-5", "-4", "-3", "-2", "-1", "0", "+1", "+2", "+3", "+4", "+5"];

/// Варианты QUALITY; средний, 1, выбирает сам.
pub const ECO: u8 = 0;
pub const ORIGINAL: u8 = 2;

/// Ключи своих наборов в blik.ini.
const MY_KEYS: [&str; OWN * BANDS] = [
    "my1_31", "my1_62", "my1_125", "my1_250", "my1_500", "my1_1k", "my1_2k", "my1_4k", "my1_8k", "my1_16k", "my2_31", "my2_62", "my2_125", "my2_250", "my2_500", "my2_1k", "my2_2k", "my2_4k", "my2_8k",
    "my2_16k", "my3_31", "my3_62", "my3_125", "my3_250", "my3_500", "my3_1k", "my3_2k", "my3_4k", "my3_8k", "my3_16k",
];
pub const OPTS: [Opt; MY + OWN * BANDS] = {
    let mut v = [opt("", "", "", &DBS, ZERO); MY + OWN * BANDS];
    let mut i = 0;
    while i < v.len() {
        v[i] = if i < MY { MAIN[i] } else { opt(MY_KEYS[i - MY], "", "", &DBS, ZERO) };
        i += 1;
    }
    v
};

const MAIN: [Opt; MY] = [
    opt("resume", "o_resume", "o_resume_h", &[], 1),
    opt("next", "o_next", "o_next_h", &["off", "in 5 s", "in 10 s", "at_once"], 1),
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
    opt("quality", "o_quality", "o_quality_h", &["q_eco", "q_auto", "q_orig"], 1),
    opt("aspect", "o_aspect", "", &["as_file", "4:3", "16:9", "1.85:1", "2.35:1"], 0),
    opt("bright", "o_bright", "", &STEPS, 5),
    opt("contrast", "o_contrast", "", &STEPS, 5),
    opt("satur", "o_satur", "", &STEPS, 5),
    opt("gamma", "o_gamma", "o_gamma_h", &STEPS, 5),
    opt("sharp", "o_sharp", "", &STEPS, 5),
    opt("sub_pos", "o_sub_pos", "", &["0%", "5%", "10%", "15%", "20%", "30%"], 0),
    opt("sub_edge", "o_sub_edge", "o_sub_edge_h", &["0", "1", "2", "3", "4"], 2),
    opt("sub_alpha", "o_sub_alpha", "", &["100%", "80%", "60%", "40%"], 0),
    opt("series", "o_series", "o_series_h", &[], 1),
    opt("part", "o_part", "o_part_h", &["off", "part_ask", "part_auto"], 1),
    opt("even", "o_even", "o_even_h", &[], 0),
    opt("night", "o_night", "o_night_h", &[], 0),
    opt("voice", "o_voice", "o_voice_h", &["off", "v_some", "v_more"], 0),
    opt("channels", "o_ways", "o_ways_h", &["w_stereo", "w_left", "w_right", "w_mono", "w_swap"], 0),
    opt("hold", "o_hold", "o_hold_h", &[], 1),
    opt("middle", "o_middle", "", &["nothing", "k_full", "k_pause", "k_mute", "k_next"], 0),
    opt("side", "o_side", "", &["w_files", "w_seek", "w_chaps", "nothing"], 0),
    opt("wheel_video", "o_wheel_v", "", &["w_vol", "w_seek"], 0),
    opt("panel", "o_panel", "o_panel_h", &[], 1),
    opt("scale", "o_scale", "o_scale_h", &["sc_fast", "Bicubic", "Lanczos"], 0),
    opt("fields", "o_fields", "o_fields_h", &["off", "q_auto", "f_all"], 1),
    opt("hdr", "o_hdr", "o_hdr_h", &["off", "q_auto", "hdr_turn"], 1),
    opt("eq", "eq_set", "eq_set_h", &["p_flat", "p_bass", "p_treble", "p_speech", "p_rock", "p_soft", "my 1", "my 2", "my 3"], 0),
    opt("exclusive", "o_alone", "o_alone_h", &[], 0),
    opt("after", "o_after", "o_after_h", &["nothing", "a_again", "a_close", "a_sleep", "a_off"], 0),
    opt("dark", "o_dark", "o_dark_h", &[], 0),
];

pub const SUB_SCALE: [f32; 5] = [0.75, 1.0, 1.25, 1.5, 2.0];
pub const SUB_LIFT: [f32; 6] = [0.0, 0.05, 0.1, 0.15, 0.2, 0.3];
pub const SUB_CLEAR: [f32; 4] = [1.0, 0.8, 0.6, 0.4];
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
    if let Some(n) = v.strip_prefix("in ").and_then(|v| v.strip_suffix(" s")) {
        return trf("in_sec", &[&n]);
    }
    if let Some(n) = v.strip_prefix("my ") {
        return trf("p_my", &[&n]);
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
    /// Повернуть и отразить кадр, вернуть обычную картинку.
    Turn,
    Mirror,
    Picture,
    /// Выключить обработку звука.
    Flat,
    /// Настройки в файл и из файла.
    Export,
    Import,
    /// Страница загрузки в браузере: сам плеер в сеть не выходит.
    Update,
    /// Отчёт о системе в буфер обмена.
    Report,
    /// Вернуть прежние горячие клавиши.
    Keys,
}

/// Строка окна настроек.
#[derive(Clone, Copy, PartialEq)]
pub enum Line {
    Opt(usize),
    /// Действует только сейчас и не запоминается.
    Now(u8),
    /// Полоса эквалайзера.
    Band(u8),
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
    Profile,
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

pub const KEYS: u8 = 5;
pub const LANGUAGE: u8 = 6;
pub const TABS: [Tab; 8] = [
    Tab {
        name: "tab_view",
        icon: "\u{E714}",
        lines: &[Line::Opt(RESUME), Line::Opt(NEXT), Line::Opt(AFTER), Line::Opt(SERIES), Line::Opt(PART), Line::Opt(DARK), Line::Opt(PREVIEW), Line::Opt(ARROWS), Line::Opt(SKIP), Line::Now(SPEED), Line::Opt(HOLD), Line::Loop, Line::Now(SLEEP)],
    },
    Tab {
        name: "tab_pic",
        icon: "\u{E790}",
        lines: &[
            Line::Opt(QUALITY),
            Line::Opt(SCALE),
            Line::Opt(FIELDS),
            Line::Opt(HDR),
            Line::Opt(CROP),
            Line::Opt(ASPECT),
            Line::Do(Job::Turn),
            Line::Do(Job::Mirror),
            Line::Opt(BRIGHT),
            Line::Opt(CONTRAST),
            Line::Opt(SATUR),
            Line::Opt(GAMMA),
            Line::Opt(SHARP),
            Line::Do(Job::Picture),
        ],
    },
    Tab {
        name: "sound",
        icon: "\u{E767}",
        lines: &[
            Line::Device,
            Line::Opt(LANG),
            Line::Opt(BOOST),
            Line::Now(SOUND_SHIFT),
            Line::Opt(EVEN),
            Line::Opt(NIGHT),
            Line::Opt(VOICE),
            Line::Opt(WAYS),
            Line::Opt(ALONE),
            Line::Opt(EQ),
            Line::Band(0),
            Line::Band(1),
            Line::Band(2),
            Line::Band(3),
            Line::Band(4),
            Line::Band(5),
            Line::Band(6),
            Line::Band(7),
            Line::Band(8),
            Line::Band(9),
            Line::Do(Job::Flat),
        ],
    },
    Tab {
        name: "subs",
        icon: "\u{ED1E}",
        lines: &[
            Line::Opt(SUBS),
            Line::Opt(SUB_LOOK),
            Line::Opt(SUB_SIZE),
            Line::Opt(SUB_POS),
            Line::Opt(SUB_EDGE),
            Line::Opt(SUB_ALPHA),
            Line::Opt(SUB_BACK),
            Line::Now(SUB_SHIFT),
        ],
    },
    Tab {
        name: "tab_window",
        icon: "\u{E8B9}",
        lines: &[Line::Top, Line::Stats, Line::Opt(HIDE), Line::Opt(LEFT), Line::Opt(ONE_WINDOW), Line::Opt(RECENT), Line::Opt(WHEEL_V), Line::Opt(WHEEL), Line::Opt(MIDDLE), Line::Opt(SIDE), Line::Opt(PANEL), Line::Opt(PRELOAD)],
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
        lines: &[Line::Version, Line::Do(Job::Update), Line::Ffmpeg, Line::Profile, Line::Do(Job::Export), Line::Do(Job::Import), Line::Do(Job::Assoc), Line::Do(Job::Report), Line::Do(Job::Forget), Line::Do(Job::Keys), Line::Do(Job::Reset)],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bends_curves() {
        let mut o = defaults();
        assert_eq!(curve(&o).map(eq_db), [0.0; BANDS]);
        o[EQ] = 1;
        assert!(bend(&mut o, 0, -1) && bend(&mut o, 9, 99));
        // Готовый набор остался готовым, а изменённый стал первым своим.
        assert_eq!((OPTS[EQ].vals[o[EQ] as usize], curve(&o)[..3].to_vec(), curve(&o)[9]), ("my 1", vec![17, 17, 16], 24));
        for (n, my) in [(2, "my 2"), (3, "my 3")] {
            o[EQ] = n;
            assert!(bend(&mut o, 5, 1));
            assert_eq!(OPTS[EQ].vals[o[EQ] as usize], my);
        }
        o[EQ] = 0;
        let was = o;
        assert!(!bend(&mut o, 5, 1) && o == was);
        let mut o = defaults();
        old_band(&mut o, 0, 4);
        assert_eq!(o, defaults());
        old_band(&mut o, 4, 7);
        assert_eq!(curve(&o).map(eq_db), [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 9.0, 9.0]);
    }
    #[test]
    fn options_are_sane() {
        for (i, o) in OPTS.iter().enumerate().take(MY) {
            assert!(o.def < o.count(), "{}", o.key);
            assert!(OPTS.iter().filter(|x| x.key == o.key).count() == 1, "{}", o.key);
            let shown = TABS.iter().flat_map(|t| t.lines).filter(|l| **l == Line::Opt(i)).count();
            assert_eq!(shown, 1, "{} есть в окне ровно один раз", o.key);
        }
        assert_eq!(OPTS[EQ].vals.len(), CURVES.len() + OWN);
        assert_eq!(OPTS[SUB_SIZE].vals.len(), SUB_SCALE.len());
        assert_eq!((OPTS[SUB_POS].vals.len(), OPTS[SUB_ALPHA].vals.len()), (SUB_LIFT.len(), SUB_CLEAR.len()));
        assert_eq!(OPTS[ASPECT].vals.len(), ASPECTS.len());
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
