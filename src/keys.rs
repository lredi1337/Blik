//! Горячие клавиши: какие действия бывают, чем вызываются и как называются клавиши.
//! Что действие делает, решает app.rs.

use crate::lang::{tr, trf};

pub const CTRL: u16 = 0x100;
pub const SHIFT: u16 = 0x200;

#[derive(Clone, Copy, PartialEq, Debug)]
#[repr(u8)]
pub enum Do {
    Pause,
    Back,
    Fwd,
    Home,
    Goto,
    Mark,
    Prev,
    Next,
    Full,
    Screen,
    Louder,
    Quieter,
    Mute,
    Slower,
    Faster,
    Fast,
    FrameBack,
    FrameFwd,
    ChapNext,
    ChapPrev,
    Loop,
    Ab,
    Sleep,
    Audio,
    Subs,
    SoundMinus,
    SoundPlus,
    SubMinus,
    SubPlus,
    CuePrev,
    CueNext,
    CueCopy,
    Find,
    Skip,
    Crop,
    Shot,
    Rotate,
    Mirror,
    Fit,
    Real,
    Device,
    List,
    Recent,
    Last,
    Open,
    Top,
    Stats,
    Settings,
    Delete,
    Close,
}

pub struct Bind {
    pub what: Do,
    /// Имя в blik.ini (после key_) и в подсказках: {имя}.
    pub id: &'static str,
    /// Имя надписи.
    pub name: &'static str,
    /// Код клавиши Windows и CTRL, SHIFT.
    pub def: u16,
}

const fn bind(what: Do, id: &'static str, name: &'static str, def: u16) -> Bind {
    Bind { what, id, name, def }
}

pub const N: usize = 50;
/// Порядок тот же, что в Do.
pub const BINDS: [Bind; N] = [
    bind(Do::Pause, "pause", "k_pause", 0x20),
    bind(Do::Back, "back", "k_back", 0x25),
    bind(Do::Fwd, "fwd", "k_fwd", 0x27),
    bind(Do::Home, "home", "k_home", 0x24),
    bind(Do::Goto, "goto", "goto", CTRL | b'G' as u16),
    bind(Do::Mark, "mark", "mark_add", CTRL | b'B' as u16),
    bind(Do::Prev, "prev", "k_prev", 0x21),
    bind(Do::Next, "next", "k_next", 0x22),
    bind(Do::Full, "full", "k_full", b'F' as u16),
    bind(Do::Screen, "screen", "k_screen", CTRL | b'M' as u16),
    bind(Do::Louder, "louder", "k_louder", 0x26),
    bind(Do::Quieter, "quieter", "k_quieter", 0x28),
    bind(Do::Mute, "mute", "k_mute", b'M' as u16),
    bind(Do::Slower, "slower", "k_slower", 0xDB),
    bind(Do::Faster, "faster", "k_faster", 0xDD),
    bind(Do::Fast, "fast", "k_fast", b'W' as u16),
    bind(Do::FrameBack, "frame_back", "k_frame_back", 0xBC),
    bind(Do::FrameFwd, "frame_fwd", "k_frame_fwd", 0xBE),
    bind(Do::ChapNext, "chap_next", "k_chap_next", b'N' as u16),
    bind(Do::ChapPrev, "chap_prev", "k_chap_prev", b'B' as u16),
    bind(Do::Loop, "loop", "loop", b'L' as u16),
    bind(Do::Ab, "ab", "k_ab", b'X' as u16),
    bind(Do::Sleep, "sleep", "sleep", b'Z' as u16),
    bind(Do::Audio, "audio", "k_audio", b'A' as u16),
    bind(Do::Subs, "subs", "k_subs", b'S' as u16),
    bind(Do::SoundMinus, "sound_minus", "k_sound_minus", b'J' as u16),
    bind(Do::SoundPlus, "sound_plus", "k_sound_plus", b'K' as u16),
    bind(Do::SubMinus, "sub_minus", "k_sub_minus", b'G' as u16),
    bind(Do::SubPlus, "sub_plus", "k_sub_plus", b'H' as u16),
    bind(Do::CuePrev, "cue_prev", "k_cue_prev", b'Y' as u16),
    bind(Do::CueNext, "cue_next", "k_cue_next", b'U' as u16),
    bind(Do::CueCopy, "cue_copy", "k_cue_copy", CTRL | b'C' as u16),
    bind(Do::Find, "find", "find", CTRL | b'F' as u16),
    bind(Do::Skip, "skip_part", "k_skip", b'I' as u16),
    bind(Do::Crop, "crop", "o_crop", b'C' as u16),
    bind(Do::Shot, "shot", "shot", b'P' as u16),
    bind(Do::Rotate, "rotate", "k_rotate", b'R' as u16),
    bind(Do::Mirror, "mirror", "k_mirror", b'V' as u16),
    bind(Do::Fit, "fit", "k_fit", b'0' as u16),
    bind(Do::Real, "real", "k_real", b'1' as u16),
    bind(Do::Device, "device", "device", b'D' as u16),
    bind(Do::List, "list", "k_list", b'Q' as u16),
    bind(Do::Recent, "recent", "recents", CTRL | b'H' as u16),
    bind(Do::Last, "last", "k_last", CTRL | SHIFT | b'T' as u16),
    bind(Do::Open, "open", "open", b'O' as u16),
    bind(Do::Top, "top", "top", b'T' as u16),
    bind(Do::Stats, "stats", "k_stats", 0x09),
    bind(Do::Settings, "settings", "settings", 0x70),
    bind(Do::Delete, "delete", "delete", 0x2E),
    bind(Do::Close, "close", "k_close", CTRL | b'W' as u16),
];

/// Клавиша каждого действия; 0: никакая.
pub type Keys = [u16; N];

pub fn defaults() -> Keys {
    std::array::from_fn(|i| BINDS[i].def)
}

/// Действие для нажатой клавиши. Лишний Shift не мешает, а Ctrl меняет смысл.
pub fn find(keys: &Keys, code: u16) -> Option<Do> {
    let at = |c: u16| keys.iter().position(|k| *k == c && c != 0).map(|i| BINDS[i].what);
    at(code).or_else(|| at(code & !SHIFT))
}

/// Можно ли назначить: не модификатор сам по себе, не Win, не Esc и не замки.
pub fn allowed(code: u16) -> bool {
    !matches!(code & 0xFF, 0..=0x07 | 0x0A..=0x0C | 0x10..=0x1F | 0x5B..=0x5F | 0x90..=0x91 | 0xA0..=0xB9 | 0xE5..=0xFF)
}

/// Назначает клавишу; то же сочетание у другого действия снимается, оно и возвращается.
pub fn assign(keys: &mut Keys, i: usize, code: u16) -> Option<usize> {
    let old = keys.iter().enumerate().position(|(n, k)| code != 0 && n != i && *k == code);
    if let Some(n) = old {
        keys[n] = 0;
    }
    keys[i] = code;
    old
}

pub fn name(code: u16) -> String {
    let k = code & 0xFF;
    let s = match k {
        0 => return "—".into(),
        0x08 => "Backspace",
        0x09 => "Tab",
        0x0D => "Enter",
        0x20 => tr("space"),
        0x21 => "PageUp",
        0x22 => "PageDown",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "←",
        0x26 => "↑",
        0x27 => "→",
        0x28 => "↓",
        0x2D => "Insert",
        0x2E => "Delete",
        0x6A => "Num *",
        0x6B => "Num +",
        0x6D => "Num −",
        0x6E => "Num .",
        0x6F => "Num /",
        0xBA => ";",
        0xBB => "=",
        0xBC => ",",
        0xBD => "-",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDB => "[",
        0xDC | 0xE2 => "\\",
        0xDD => "]",
        0xDE => "'",
        _ => "",
    };
    let s = match k {
        _ if !s.is_empty() => s.to_string(),
        0x30..=0x39 | 0x41..=0x5A => (k as u8 as char).to_string(),
        0x60..=0x69 => format!("Num {}", k - 0x60),
        0x70..=0x87 => format!("F{}", k - 0x6F),
        _ => trf("key_code", &[&k]),
    };
    format!("{}{}{s}", if code & CTRL > 0 { "Ctrl+" } else { "" }, if code & SHIFT > 0 { "Shift+" } else { "" })
}

/// Подставляет в подсказку нынешние клавиши вместо {имён}.
pub fn fill(keys: &Keys, s: &str) -> String {
    let mut s = s.to_string();
    for (b, k) in BINDS.iter().zip(keys) {
        if !s.contains('{') {
            break;
        }
        s = s.replace(&format!("{{{}}}", b.id), &name(*k));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binds_are_sane() {
        let d = defaults();
        for (i, b) in BINDS.iter().enumerate() {
            assert_eq!(b.what as usize, i, "{}", b.id);
            assert!(allowed(b.def), "{}", b.id);
            assert_eq!(BINDS.iter().filter(|x| x.id == b.id).count(), 1, "{}", b.id);
            assert_eq!(d.iter().filter(|k| **k == b.def).count(), 1, "{}", b.id);
        }
        // Все подсказки в настройках знают свои клавиши.
        for o in &crate::settings::OPTS {
            assert!(!fill(&d, tr(o.hint)).contains('{'), "{}", o.hint);
        }
    }
    #[test]
    fn keys_move() {
        let mut k = defaults();
        assert_eq!(find(&k, b'T' as u16), Some(Do::Top));
        assert_eq!(find(&k, SHIFT | b'T' as u16), Some(Do::Top));
        assert_eq!(find(&k, CTRL | SHIFT | b'T' as u16), Some(Do::Last));
        assert_eq!(find(&k, CTRL | b'T' as u16), None);
        assert_eq!(find(&k, 0), None);
        // J забирает перемотка, «звук раньше» остаётся без клавиши.
        assert_eq!(assign(&mut k, Do::Back as usize, b'J' as u16), Some(Do::SoundMinus as usize));
        assert_eq!((find(&k, b'J' as u16), k[Do::SoundMinus as usize]), (Some(Do::Back), 0));
        assert_eq!(assign(&mut k, Do::Back as usize, b'J' as u16), None);
        assert_eq!((assign(&mut k, Do::Mute as usize, 0), k[Do::Back as usize]), (None, b'J' as u16));
        assert!(!allowed(0x11) && !allowed(CTRL | 0x11) && !allowed(0x1B) && allowed(0x0D) && allowed(SHIFT | 0x70));
        assert_eq!(name(CTRL | SHIFT | b'T' as u16), "Ctrl+Shift+T");
        assert_eq!(fill(&k, "{back}: назад, {last}"), "J: назад, Ctrl+Shift+T");
    }
}
