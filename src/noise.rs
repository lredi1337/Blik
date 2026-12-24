//! Случайно испорченные файлы: разбор не должен ни падать, ни зависать.

use crate::{ass, files, fx, gapless, pics, subs};
use std::path::Path;

struct Dice(u64);

impl Dice {
    fn n(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % n.max(1)
    }
    /// Портит байты: заменяет, вставляет слово, вырезает и повторяет куски.
    fn spoil(&mut self, good: &[u8], words: &[&str]) -> Vec<u8> {
        let mut v = good.to_vec();
        for _ in 0..1 + self.n(8) {
            let (i, len) = (self.n(v.len()), 1 + self.n(24));
            let end = (i + len).min(v.len());
            match self.n(5) {
                0 if i < v.len() => v[i] = self.n(256) as u8,
                1 => drop(v.drain(i..end)),
                2 => {
                    let part = v[i..end].to_vec();
                    v.splice(i..i, part);
                }
                3 if !words.is_empty() => {
                    let w = words[self.n(words.len())].bytes();
                    v.splice(i..i, w);
                }
                _ if i < v.len() => v[i] ^= 1 << self.n(8),
                _ => {}
            }
        }
        v
    }
}

const WORDS: &[&str] = &["-1", "0", "99999999999999999999", "1e308", "-1e308", "NaN", "inf", "\\", "{", "}", "(", ")", ",", "\n", "\r\n\r\n", " --> ", "я", "\u{0}", "%", ":", "\\t(", "\\p1", "\\k-5", "\\clip(", "\\r", "&H", "\\fscx0", "\\N"];

const ASS: &str = "[Script Info]\nPlayResX: 640\nPlayResY: 360\nWrapStyle: 2\n[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\nStyle: A,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,-1,0,0,0,100,100,0,0,1,2,2,2,10,10,10,1\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.00,0:00:05.00,A,,0,0,0,,{\\move(1,2,3,4,0,500)\\t(0,900,2,\\frz30\\fs40\\c&H00FF00&)\\k20}раз {\\kf30\\clip(m 0 0 l 9 9 b 1 1 2 2 3 3)}два{\\p1}m 0 0 l 100 0 100 100 s 1 1 2 2 3 3 c{\\p0}\\Nтри{\\fad(100,200)\\an8\\org(1,1)}\nDialogue: 1,0:00:02.00,0:00:04.00,A,,0,0,0,Banner;5;1;2,текст\nDialogue: 1,0:00:02.00,0:00:04.00,A,,0,0,0,Scroll up;1;200;5,текст\n";
const SRT: &str = "1\n00:00:01,000 --> 00:00:03,500 X1:10\n<i>раз</i> {\\an8}два\n\n2\n00:00:04,000 --> 00:00:05,000\n<font color=\"red\">три\n\n";

#[test]
fn text_survives() {
    let mut d = Dice(0x9e37_79b9_7f4a_7c15);
    for i in 0..20_000 {
        let styled = i % 2 == 0;
        let s = subs::decode(&d.spoil(if styled { ASS } else { SRT }.as_bytes(), WORDS));
        subs::retimed(&s, |t| t * 1.04 - 1.0);
        if styled {
            let doc = ass::Doc::parse(s);
            for t in [0.0, 1.0, 2.5, 4.99, 1e9] {
                doc.plain(t);
                for k in doc.active(t) {
                    let l = doc.line(k, t);
                    (l.at(t as f32 * 1000.0, 4000.0), l.sung(500.0));
                }
            }
        } else {
            let v = subs::Lines::parse(s);
            (v.at(1.5), v.near(2.0, 1), v.all());
        }
    }
    let settings = files::Config::load().portable();
    for _ in 0..20_000 {
        let s = d.spoil(b"0,0 m 0 0 l 100 0 100 100 b 1 1 2 2 3 3 s 4 4 5 5 6 6 p 7 7 c n 3 3", WORDS);
        ass::drawing(&String::from_utf8_lossy(&s));
        files::Config::load().take(&String::from_utf8_lossy(&d.spoil(settings.as_bytes(), WORDS)));
    }
}

/// Куски PGS и DVD внутри потока, который отдаёт ffmpeg.
#[test]
fn pictures_survive() {
    let el = |id: &[u8], b: &[u8]| [id, &(0x1000_0000u32 | b.len() as u32).to_be_bytes(), b].concat();
    let seg = |k: u8, b: &[u8]| [&[k][..], &(b.len() as u16).to_be_bytes(), b].concat();
    let pgs = [
        seg(0x16, &[7, 128, 4, 56, 16, 0, 1, 128, 0, 0, 1, 0, 1, 0, 0, 0, 100, 0, 100]),
        seg(0x14, &[0, 0, 1, 235, 128, 128, 255, 2, 16, 128, 128, 128]),
        seg(0x15, &[0, 1, 0, 0xc0, 0, 0, 20, 0, 8, 0, 4, 1, 1, 0, 0x86, 2, 0, 0, 0, 0x48, 1, 0, 0, 2, 2]),
        seg(0x80, &[]),
    ]
    .concat();
    let dvd = [0u8, 40, 0, 12, 0x12, 0x34, 0x56, 0x78, 0x9a, 0xbc, 0, 0, 0, 0, 0, 34, 3, 1, 2, 4, 0xff, 0xf0, 5, 0, 0, 7, 0, 0, 3, 6, 0, 4, 0, 8, 0, 90, 0, 34, 2, 0xff];
    let film = |codec: &[u8], b: &[u8]| {
        let block = [&[0x81, 0, 10, 0][..], b].concat();
        let track = [el(&[0x86], codec), el(&[0x63, 0xA2], b"size: 720x576\npalette: 000000, ffffff, 808080, 101010\n")].concat();
        let cluster = [el(&[0xE7], &[1]), el(&[0xA0], &[el(&[0xA1], &block), el(&[0x9B], &[200])].concat()), el(&[0xA3], &block)].concat();
        el(&[0x18, 0x53, 0x80, 0x67], &[el(&[0x16, 0x54, 0xAE, 0x6B], &el(&[0xAE], &track)), el(&[0x1F, 0x43, 0xB6, 0x75], &cluster)].concat())
    };
    let good = [film(b"S_HDMV/PGS", &pgs), film(b"S_VOBSUB", &dvd)];
    let mut d = Dice(77);
    let mut seen = 0;
    for i in 0..6000 {
        let b = if i < 2 { good[i].clone() } else { d.spoil(&good[i % 2], &[]) };
        let Some(p) = pics::Pics::read(&b[..], |_| ()) else { continue };
        for t in [0.0, 0.02, 0.1, 5.0] {
            if let Some(k) = p.at(t) {
                seen += p.show(k).len();
            }
        }
        (p.canvas(), p.near(0.0, 1));
    }
    assert!(seen > 0);
}

#[test]
fn sound_heads_survive() {
    let mut mp3 = vec![0u8; 700];
    mp3[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    mp3[36..40].copy_from_slice(b"Info");
    mp3[40..44].copy_from_slice(&[0, 0, 0, 15]);
    mp3[156..165].copy_from_slice(b"LAME3.100");
    let page = |at: u64, f: u8| [&b"OggS\0"[..], &[f], &at.to_le_bytes(), &[0; 12], &[2, 5, 4], &[0xfc; 9]].concat();
    let opus = [page(0, 2), page(960, 0), page(1900, 4)].concat();
    let bx = |k: &[u8; 4], b: &[u8]| [&(b.len() as u32 + 8).to_be_bytes()[..], k, b].concat();
    let m4a = [bx(b"ftyp", b"M4A \0\0\0\0"), bx(b"moov", &bx(b"udta", &bx(b"meta", &[&[0; 4][..], &bx(b"ilst", &bx(b"----", b" 00000000 00000840 000001C0 0000000000001000"))].concat())))].concat();
    let dir = std::env::temp_dir().join(format!("blik-noise-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut d = Dice(5);
    for i in 0..1500 {
        let (good, ext) = [(&mp3, "mp3"), (&opus, "opus"), (&m4a, "m4a")][i % 3];
        let p = dir.join(format!("x.{ext}"));
        std::fs::write(&p, d.spoil(good, &["LAME", "OggS", "moov"])).unwrap();
        let (a, b) = gapless::edges(Path::new(&p));
        assert!(a.is_finite() && b.is_finite() && a >= 0.0 && b >= 0.0);
        let _ = fx::replay_gain(&p);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}
