//! Чтение MKV и WebM: где в файле лежит каждый сжатый кадр. Ничего не читает вперёд:
//! готовое чтение Windows держит в памяти до десятка секунд фильма.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Result;
use std::sync::{Arc, OnceLock};
use windows::Win32::Media::MediaFoundation::*;
use windows::core::GUID;

use crate::demux::{Cursor, Disk, Packet, Track, num_be};

const CLUSTER: u64 = 0x1F43B675;
/// За сколько до нужного места начинать звук: декодеру нужен разгон.
const RUN_UP: i64 = 1_000_000;

struct Movie {
    /// Сколько наносекунд в одной единице времени.
    scale: u64,
    /// Начало первого куска с кадрами.
    first: u64,
    /// Оглавление: время, дорожка и начало куска.
    cues: Vec<(i64, u64, u64)>,
    /// То же без оглавления: время и начало каждого куска.
    index: OnceLock<Vec<(i64, u64)>>,
}

struct Info {
    no: u64,
    len: i64,
}

/// Число с длиной в первых битах. mask: убрать эти биты.
fn vint(b: &[u8], mask: bool) -> Option<(u64, usize)> {
    let n = b.first()?.leading_zeros() as usize + 1;
    if n > 8 || b.len() < n {
        return None;
    }
    let first = if mask { b[0] as u64 & ((1u64 << (8 - n)) - 1) } else { b[0] as u64 };
    Some((b[1..n].iter().fold(first, |v, x| v << 8 | *x as u64), n))
}

/// Номер, начало содержимого и его длина; длина MAX: не записана.
fn head(b: &[u8]) -> Option<(u64, usize, u64)> {
    let (id, i) = vint(b, false).filter(|v| v.1 <= 4)?;
    let (len, k) = vint(&b[i..], true)?;
    Some((id, i + k, if len == (1u64 << (7 * k)) - 1 { u64::MAX } else { len }))
}

/// Перебирает вложенные записи.
fn each<'a>(mut b: &'a [u8], mut f: impl FnMut(u64, &'a [u8])) {
    while let Some((id, at, len)) = head(b) {
        let end = (at as u64).saturating_add(len).min(b.len() as u64) as usize;
        f(id, &b[at..end]);
        b = &b[end..];
    }
}

/// Записи, которые бывают рядом с кадрами: всё прочее значит, что файл повреждён.
fn known(id: u64) -> bool {
    [CLUSTER, 0xE7, 0xA3, 0xA0, 0xA1, 0xAF, 0xAB, 0xA7, 0x5854, 0xEC, 0xBF, 0x1C53BB6B, 0x1254C367, 0x1043A770, 0x1941A469, 0x114D9B74, 0x1549A966, 0x1654AE6B, 0x18538067, 0x1A45DFA3].contains(&id)
}

fn kind(codec: &str) -> Option<GUID> {
    Some(match codec {
        "V_MPEG4/ISO/AVC" => MFVideoFormat_H264,
        "V_MPEGH/ISO/HEVC" => MFVideoFormat_HEVC,
        "V_AV1" => MFVideoFormat_AV1,
        "V_VP9" => MFVideoFormat_VP90,
        "V_VP8" => MFVideoFormat_VP80,
        "A_AC3" => MFAudioFormat_Dolby_AC3,
        "A_EAC3" => MFAudioFormat_Dolby_DDPlus,
        "A_MPEG/L3" => MFAudioFormat_MP3,
        "A_OPUS" => MFAudioFormat_Opus,
        "A_FLAC" => MFAudioFormat_FLAC,
        s if s.starts_with("A_AAC") => MFAudioFormat_AAC,
        _ => return None,
    })
}

/// Дорожки файла; None: пусть читает Windows.
pub fn open(f: &Arc<File>) -> Option<Vec<Track>> {
    let mut d = Disk::new(f, 4096).ok()?;
    let mut m = Movie { scale: 1_000_000, first: 0, cues: vec![], index: OnceLock::new() };
    let (mut at, mut base, mut tracks, mut toc) = (0, 0, vec![], None);
    let whole = |d: &Disk, at: u64, len: u64| {
        let mut v = vec![0; usize::try_from(len).ok().filter(|n| *n <= 64 << 20)?];
        d.read(at, &mut v).ok()?;
        Some(v)
    };
    while m.first == 0 {
        let (id, skip, len) = head(d.peek(at, 12).ok()?)?;
        let body = at + skip as u64;
        match id {
            0x18538067 => {
                (at, base) = (body, body);
                continue;
            }
            CLUSTER => {
                m.first = at;
                break;
            }
            0x114D9B74 => each(&whole(&d, body, len)?, |id, b| {
                let (mut what, mut place) = (0, 0);
                each(b, |id, b| match id {
                    0x53AB => what = num_be(b),
                    0x53AC => place = num_be(b),
                    _ => {}
                });
                if id == 0x4DBB && what == 0x1C53BB6B {
                    toc = Some(place);
                }
            }),
            0x1549A966 => each(&whole(&d, body, len)?, |id, b| {
                if id == 0x2AD7B1 {
                    m.scale = num_be(b).max(1);
                }
            }),
            0x1654AE6B => each(&whole(&d, body, len)?, |id, b| {
                if id == 0xAE {
                    tracks.push(track(b));
                }
            }),
            0x1C53BB6B => m.cues = cues(&whole(&d, body, len)?),
            _ => {}
        }
        at = body.checked_add(len)?;
    }
    if m.cues.is_empty()
        && let Some(at) = toc.and_then(|p| base.checked_add(p))
        && let Some((0x1C53BB6B, skip, len)) = d.peek(at, 12).ok().and_then(head)
        && let Some(b) = whole(&d, at + skip as u64, len)
    {
        m.cues = cues(&b);
    }
    m.cues.iter_mut().for_each(|c| c.2 = c.2.saturating_add(base));
    let m = Arc::new(m);
    // Дорожку, которую не понимаем, пропускаем: если она нужна, не сойдётся число дорожек.
    Some(
        tracks
            .into_iter()
            .flatten()
            .map(|(kind, info, lead, nal, strip)| {
                let video = crate::demux::is_video(&kind);
                Track { kind, lead, nal, strip, cursor: Box::new(Reel { d: d.again(4096), m: m.clone(), i: info, video, at: m.first, time: 0, ready: VecDeque::new(), from: None }) }
            })
            .collect(),
    )
}

fn track(b: &[u8]) -> Option<(GUID, Info, Vec<u8>, bool, Vec<u8>)> {
    let (mut no, mut len, mut codec, mut private, mut strip, mut odd) = (0, 0, String::new(), &b[..0], vec![], false);
    each(b, |id, b| match id {
        0xD7 => no = num_be(b),
        0x23E383 => len = num_be(b),
        0x86 => codec = String::from_utf8_lossy(b).trim_end_matches('\0').into(),
        0x63A2 => private = b,
        // Сжатие самих кадров: умеем только вырезанное общее начало.
        0x6D80 => each(b, |_, b| {
            each(b, |id, b| match id {
                0x5034 => {
                    let mut way = 0;
                    each(b, |id, b| match id {
                        0x4254 => way = num_be(b),
                        0x4255 => strip = b.to_vec(),
                        _ => {}
                    });
                    odd |= way != 3;
                }
                0x5035 => odd = true,
                _ => {}
            })
        }),
        _ => {}
    });
    let kind = kind(&codec).filter(|_| !odd && no > 0)?;
    let (lead, nal) = crate::demux::lead(&kind, private)?;
    Some((kind, Info { no, len: (len / 100) as i64 }, lead, nal, strip))
}

fn cues(b: &[u8]) -> Vec<(i64, u64, u64)> {
    let mut v = vec![];
    each(b, |id, b| {
        if id != 0xBB {
            return;
        }
        let mut time = 0;
        each(b, |id, b| match id {
            0xB3 => time = num_be(b) as i64,
            0xB7 => {
                let (mut track, mut place) = (0, None);
                each(b, |id, b| match id {
                    0xF7 => track = num_be(b),
                    0xF1 => place = Some(num_be(b)),
                    _ => {}
                });
                v.extend(place.map(|p| (time, track, p)));
            }
            _ => {}
        });
    });
    v.sort();
    v
}

/// Чтение одной дорожки.
struct Reel {
    d: Disk,
    m: Arc<Movie>,
    i: Info,
    video: bool,
    /// Следующая запись файла и время текущего куска.
    at: u64,
    time: i64,
    ready: VecDeque<Packet>,
    /// После перемотки пропускаем всё, что раньше этого времени.
    from: Option<i64>,
}

impl Reel {
    fn ts(&self, t: i64) -> i64 {
        (t as i128 * self.m.scale as i128 / 100) as i64
    }

    /// Следующая запись; длина не больше остатка файла. None: файл кончился.
    fn record(&mut self) -> Result<Option<(u64, u64, u64)>> {
        loop {
            if self.at >= self.d.size {
                return Ok(None);
            }
            if let Some((id, skip, len)) = head(self.d.peek(self.at, 12)?) {
                let body = self.at + skip as u64;
                let nests = [CLUSTER, 0x18538067].contains(&id);
                if known(id) && (nests || len <= self.d.size.saturating_sub(body)) {
                    return Ok(Some((id, body, len)));
                }
            }
            // Файл повреждён или обрезан: продолжаем со следующего целого куска.
            let mut b = vec![0; 1 << 16];
            let mut p = self.at + 1;
            self.at = loop {
                let n = b.len().min(self.d.size.saturating_sub(p) as usize);
                if n < 4 {
                    self.at = self.d.size;
                    return Ok(None);
                }
                self.d.read(p, &mut b[..n])?;
                if let Some(i) = b[..n].windows(4).position(|w| w == [0x1F, 0x43, 0xB6, 0x75]) {
                    break p + i as u64;
                }
                p += n as u64 - 3;
            };
        }
    }

    /// Переходит к следующей записи с кадрами нашей дорожки и ставит их в ready. false: файл кончился.
    fn more(&mut self) -> Result<bool> {
        while let Some((id, body, len)) = self.record()? {
            if id == CLUSTER || id == 0x18538067 {
                self.at = body;
                continue;
            }
            self.at = body + len;
            match id {
                0xE7 => self.time = num_be(self.d.peek(body, len.min(8) as usize)?) as i64,
                0xA3 => self.block(body, len, None, None)?,
                0xA0 => {
                    let (mut p, mut block, mut span, mut key) = (body, None, None, true);
                    while p < body + len {
                        let Some((id, skip, n)) = head(self.d.peek(p, 12)?) else { break };
                        let b = p + skip as u64;
                        match id {
                            0xA1 => block = Some((b, n)),
                            0x9B => span = Some(num_be(self.d.peek(b, n.min(8) as usize)?) as i64),
                            0xFB => key = false,
                            _ => {}
                        }
                        p = b.saturating_add(n);
                    }
                    if let Some((b, n)) = block.filter(|(b, n)| b.saturating_add(*n) <= body + len) {
                        self.block(b, n, Some(key), span)?;
                    }
                }
                _ => {}
            }
            if !self.ready.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Разбирает заголовок блока: кадр или несколько склеенных.
    fn block(&mut self, at: u64, len: u64, key: Option<bool>, span: Option<i64>) -> Result<()> {
        let no = self.i.no;
        // Больше места заголовок склеенных кадров не занимает.
        let h = self.d.peek(at, len.min(2048) as usize)?;
        let Some((n, i)) = vint(h, true) else { return Ok(()) };
        let Some(&[a, b, flags]) = h.get(i..i + 3) else { return Ok(()) };
        if n != no {
            return Ok(());
        }
        let mut p = i + 3;
        let lace = flags >> 1 & 3;
        let mut sizes: Vec<u64> = vec![];
        if lace > 0 {
            let Some(count) = h.get(p).map(|c| *c as usize) else { return Ok(()) };
            p += 1;
            match lace {
                1 => {
                    for _ in 0..count {
                        let mut s = 0;
                        loop {
                            let Some(x) = h.get(p) else { return Ok(()) };
                            (s, p) = (s + *x as u64, p + 1);
                            if *x < 255 {
                                break;
                            }
                        }
                        sizes.push(s);
                    }
                }
                3 => {
                    let mut s = 0i64;
                    for k in 0..count {
                        let Some((v, n)) = h.get(p..).and_then(|h| vint(h, true)) else { return Ok(()) };
                        s = if k == 0 { v as i64 } else { s + v as i64 - ((1i64 << (7 * n - 1)) - 1) };
                        if s < 0 {
                            return Ok(());
                        }
                        (p, sizes) = (p + n, [sizes, vec![s as u64]].concat());
                    }
                }
                _ => sizes = vec![(len - p as u64) / (count as u64 + 1); count],
            }
        }
        let used = p as u64 + sizes.iter().sum::<u64>();
        if used > len {
            return Ok(());
        }
        sizes.push(len - used);
        let ts = self.ts(self.time + i16::from_be_bytes([a, b]) as i64);
        let each = span.map_or(self.i.len, |s| self.ts(s) / sizes.len() as i64);
        let mut from = at + p as u64;
        for (k, s) in sizes.into_iter().enumerate() {
            self.ready.push_back(Packet { at: from, size: s as u32, key: !self.video || key.unwrap_or(flags & 128 != 0), ts: ts + each * k as i64, len: each });
            from += s;
        }
        Ok(())
    }

    /// Начала кусков, если оглавления нет.
    fn index(&mut self) -> Result<Arc<Movie>> {
        if self.m.index.get().is_none() {
            let mut v: Vec<(i64, u64)> = vec![];
            self.at = self.m.first;
            while let Some((id, body, len)) = self.record()? {
                match id {
                    CLUSTER => {
                        let from = self.at;
                        self.at = body;
                        // Время записано в самом начале куска.
                        for _ in 0..3 {
                            let Some((id, b, n)) = self.record()? else { break };
                            if id == 0xE7 {
                                v.push((num_be(self.d.peek(b, n.min(8) as usize)?) as i64, from));
                                break;
                            }
                            if id == CLUSTER {
                                break;
                            }
                            self.at = b + n;
                        }
                        self.at = if len <= self.d.size.saturating_sub(body) { body + len } else { body };
                    }
                    0x18538067 => self.at = body,
                    _ => self.at = body + len,
                }
            }
            let _ = self.m.index.set(v);
        }
        Ok(self.m.clone())
    }

    /// Последний ключевой кадр не позже t, если читать с места at: где он записан и время его куска.
    fn key(&mut self, at: u64, t: i64) -> Result<Option<(u64, i64)>> {
        let mut found = None;
        (self.at, self.time) = (at, 0);
        self.ready.clear();
        loop {
            let from = self.at;
            if !self.more()? {
                break;
            }
            let p = self.ready.drain(..).next().unwrap();
            if p.key && p.ts <= t {
                found = Some((from, self.time));
            } else if self.ts(self.time) > t || p.key {
                break;
            }
        }
        Ok(found)
    }
}

impl Cursor for Reel {
    fn next(&mut self) -> Result<Option<Packet>> {
        loop {
            let Some(p) = self.ready.pop_front() else {
                if self.more()? {
                    continue;
                }
                return Ok(None);
            };
            if let Some(t) = self.from {
                if self.video && !p.key || !self.video && p.ts + p.len <= t {
                    continue;
                }
                self.from = None;
            }
            return Ok(Some(p));
        }
    }

    fn seek(&mut self, t: i64) -> Result<()> {
        self.ready.clear();
        self.time = 0;
        if t <= 0 {
            (self.at, self.from) = (self.m.first, None);
            return Ok(());
        }
        let t = if self.video { t } else { (t - RUN_UP).max(0) };
        self.from = Some(t);
        let own = self.m.cues.iter().any(|c| c.1 == self.i.no);
        let mut starts: Vec<u64> = self.m.cues.iter().filter(|c| (!own || c.1 == self.i.no) && self.ts(c.0) <= t).map(|c| c.2).collect();
        // Оглавление врёт: обходимся без него.
        if let Some(at) = starts.last()
            && !matches!(head(self.d.peek(*at, 12)?), Some((CLUSTER, ..)))
        {
            starts.clear();
        }
        if starts.is_empty() {
            let m = self.index()?;
            starts = m.index.get().map_or(&[][..], |v| v).iter().take_while(|c| self.ts(c.0) <= t).map(|c| c.1).collect();
        }
        starts.dedup();
        if !self.video {
            // Звук записан вперемешку с картинкой и бывает чуть раньше неё.
            (self.at, self.time) = (starts.iter().rev().nth(1).copied().unwrap_or(self.m.first), 0);
            return Ok(());
        }
        for at in starts.into_iter().rev() {
            if let Some((at, time)) = self.key(at, t)? {
                (self.at, self.time) = (at, time);
                self.ready.clear();
                return Ok(());
            }
        }
        self.at = self.m.first;
        self.time = 0;
        Ok(())
    }
}
