//! Субтитры-картинки с Blu-ray (PGS) и DVD (VobSub). ffmpeg только переписывает дорожку
//! в поток Matroska, а разбираем и рисуем сами. Сжатые картинки лежат во временном файле:
//! на диске Blu-ray их десятки мегабайт, в памяти нужна одна.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::sync::{Arc, Mutex};

/// Больше этого с диска не забираем.
const ROOM: u64 = 1 << 30;
/// Кусок больше этого испорчен.
const BLOCK: u64 = 16 << 20;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Pgs,
    Dvd,
}

struct Set {
    start: f64,
    end: f64,
    at: u64,
    len: u32,
    /// Показывать можно, не глядя на прошлые.
    whole: bool,
    blank: bool,
}

/// Готовая картинка: место на холсте и точки BGRA, цвет уже умножен на прозрачность.
pub struct Pic {
    pub x: f32,
    pub y: f32,
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

struct Inner {
    file: File,
    size: u64,
    kind: Kind,
    /// Размер холста, для которого заданы места.
    canvas: (u32, u32),
    colors: [u32; 16],
    sets: Vec<Set>,
}

#[derive(Clone)]
pub struct Pics(Arc<Mutex<Inner>>);

impl PartialEq for Pics {
    fn eq(&self, o: &Pics) -> bool {
        Arc::ptr_eq(&self.0, &o.0)
    }
}

/// Файл, который Windows сотрёт сама, даже если плеер закроют аварийно.
fn scratch() -> Option<File> {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static N: AtomicU32 = AtomicU32::new(0);
    let p = std::env::temp_dir().join(format!("blik-subs-{}-{}.tmp", std::process::id(), N.fetch_add(1, Relaxed)));
    // DELETE_ON_CLOSE и TEMPORARY.
    File::options().read(true).write(true).create(true).truncate(true).custom_flags(0x0400_0000).attributes(0x100).open(p).ok()
}

fn be16(b: &[u8], i: usize) -> Option<usize> {
    Some((*b.get(i)? as usize) << 8 | *b.get(i + 1)? as usize)
}

fn be24(b: &[u8], i: usize) -> Option<usize> {
    Some((*b.get(i)? as usize) << 16 | be16(b, i + 1)?)
}

impl Pics {
    fn new() -> Option<Pics> {
        let i = Inner { file: scratch()?, size: 0, kind: Kind::Pgs, canvas: (1920, 1080), colors: [0; 16], sets: vec![] };
        Some(Pics(Arc::new(Mutex::new(i))))
    }

    /// Читает поток до конца; `first` зовёт, как только есть что показать.
    pub fn read(mut r: impl Read, first: impl FnOnce(Pics)) -> Option<Pics> {
        let me = Pics::new()?;
        let (mut first, mut scale, mut cluster, mut pend, mut last) = (Some(first), 1e-3, 0.0, (0.0, vec![]), None);
        while let Some((id, n)) = head(&mut r) {
            match id {
                // Внутрь этих заглядываем: Segment, Info, Tracks, TrackEntry, Cluster, BlockGroup.
                0x18538067 | 0x1549A966 | 0x1654AE6B | 0xAE | 0x1F43B675 | 0xA0 => continue,
                _ if n > BLOCK => {
                    if std::io::copy(&mut (&mut r).take(n), &mut std::io::sink()).ok()? < n {
                        break;
                    }
                    continue;
                }
                _ => {}
            }
            let mut b = vec![0; n as usize];
            if r.read_exact(&mut b).is_err() {
                break;
            }
            let num = || b.iter().take(8).fold(0u64, |a, x| a << 8 | *x as u64) as f64;
            match id {
                0x2AD7B1 => scale = num() * 1e-9,
                0x86 if b.starts_with(b"S_VOBSUB") => me.lock().kind = Kind::Dvd,
                0x63A2 => me.lock().private(&String::from_utf8_lossy(&b)),
                0xE7 => cluster = num() * scale,
                // Длительность идёт после самой картинки.
                0x9B => {
                    if let Some(i) = last {
                        let mut g = me.lock();
                        let s: &mut Set = &mut g.sets[i];
                        s.end = s.end.min(s.start + (num() * scale).max(0.05));
                    }
                }
                0xA1 | 0xA3 if b.len() > 4 => {
                    let skip = b[0].leading_zeros() as usize + 1;
                    let Some(at) = b.get(skip..skip + 2) else { continue };
                    let t = cluster + i16::from_be_bytes([at[0], at[1]]) as f64 * scale;
                    let Some(data) = b.get(skip + 3..) else { continue };
                    let mut g = me.lock();
                    if g.size > ROOM {
                        break;
                    }
                    let had = g.sets.len();
                    if g.kind == Kind::Dvd {
                        g.add_dvd(t, data);
                    } else {
                        // Картинка бывает разложена на несколько кусков, последний помечен.
                        if pend.1.is_empty() {
                            pend.0 = t;
                        }
                        pend.1.extend_from_slice(data);
                        if pend.1.len() as u64 > BLOCK {
                            pend.1.clear();
                        }
                        if segments(&pend.1).any(|s| s.0 == 0x80) {
                            g.add_pgs(pend.0, &pend.1);
                            pend.1.clear();
                        }
                    }
                    // Картинка Blu-ray держится, пока её не сменит следующая.
                    last = (g.kind == Kind::Dvd && g.sets.len() > had).then(|| g.sets.len() - 1);
                    if g.sets.iter().any(|s| !s.blank) && let Some(f) = first.take() {
                        drop(g);
                        f(me.clone());
                    }
                }
                _ => {}
            }
        }
        let any = !me.lock().sets.is_empty();
        any.then_some(me)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Номер картинки на момент t.
    pub fn at(&self, t: f64) -> Option<usize> {
        let g = self.lock();
        let i = g.sets.partition_point(|s| s.start <= t).checked_sub(1)?;
        (g.sets[i].end > t && !g.sets[i].blank).then_some(i)
    }

    pub fn canvas(&self) -> (f32, f32) {
        let (w, h) = self.lock().canvas;
        (w as f32, h as f32)
    }

    /// Кадр DVD растягивают вместе с видео, холст Blu-ray всегда с квадратными точками.
    pub fn stretched(&self) -> bool {
        self.lock().kind == Kind::Dvd
    }

    /// Начало соседней картинки: d 1 следующая, -1 прошлая.
    pub fn near(&self, t: f64, d: i32) -> Option<f64> {
        let g = self.lock();
        let mut v = g.sets.iter().filter(|s| !s.blank).map(|s| s.start);
        if d > 0 { v.find(|s| *s > t) } else { v.take_while(|s| *s < t).last() }
    }

    pub fn show(&self, i: usize) -> Vec<Pic> {
        let g = self.lock();
        let from = if g.kind == Kind::Dvd { i } else { (0..=i).rev().take(400).find(|k| g.sets[*k].whole).unwrap_or(i) };
        let mut all = vec![];
        for s in &g.sets[from..=i] {
            let mut b = vec![0; s.len as usize];
            if g.file.seek_read(&mut b, s.at).ok() != Some(b.len()) {
                return vec![];
            }
            all.push(b);
        }
        let (kind, colors, hd) = (g.kind, g.colors, g.canvas.1 > 576);
        drop(g);
        match kind {
            Kind::Pgs => pgs(&all, hd).unwrap_or_default(),
            Kind::Dvd => dvd(&all[0], &colors).into_iter().collect(),
        }
    }
}

impl Inner {
    fn put(&mut self, start: f64, end: f64, b: &[u8], whole: bool, blank: bool) {
        // Порядок по времени нужен для поиска.
        if self.sets.last().is_some_and(|s| s.start > start) || self.file.seek_write(b, self.size).ok() != Some(b.len()) {
            return;
        }
        if let Some(s) = self.sets.last_mut() {
            s.end = s.end.min(start);
        }
        self.sets.push(Set { start, end, at: self.size, len: b.len() as u32, whole, blank });
        self.size += b.len() as u64;
    }

    fn add_pgs(&mut self, t: f64, b: &[u8]) {
        let Some((_, p)) = segments(b).find(|s| s.0 == 0x16) else { return };
        let (Some(w), Some(h), Some(state), Some(n)) = (be16(p, 0), be16(p, 2), p.get(7), p.get(10)) else { return };
        if w > 0 && h > 0 {
            self.canvas = (w as u32, h as u32);
        }
        self.put(t, f64::MAX, b, *state != 0, *n == 0);
    }

    fn add_dvd(&mut self, t: f64, b: &[u8]) {
        let Some(c) = control(b) else { return };
        let end = c.stop.filter(|e| *e > c.start).map_or(t + c.start + 10.0, |e| t + e);
        self.put(t + c.start, end, b, true, false);
    }

    /// Заголовок VobSub: размер кадра и палитра.
    fn private(&mut self, s: &str) {
        for l in s.lines() {
            if let Some((w, h)) = l.strip_prefix("size:").and_then(|v| v.trim().split_once('x'))
                && let (Ok(w @ 1..=8192), Ok(h @ 1..=8192)) = (w.trim().parse(), h.trim().parse())
            {
                self.canvas = (w, h);
            }
            if let Some(v) = l.strip_prefix("palette:") {
                for (c, v) in self.colors.iter_mut().zip(v.split(',')) {
                    *c = u32::from_str_radix(v.trim(), 16).unwrap_or(0) & 0xffffff;
                }
            }
        }
    }
}

/// Заголовок элемента Matroska: код и длина.
fn head(r: &mut impl Read) -> Option<(u32, u64)> {
    let mut byte = || {
        let mut b = [0];
        r.read_exact(&mut b).ok().map(|_| b[0])
    };
    let a = byte()?;
    let mut id = a as u32;
    for _ in 0..a.leading_zeros().min(3) {
        id = id << 8 | byte()? as u32;
    }
    let a = byte()?;
    let more = a.leading_zeros().min(7);
    let mut n = a as u64 & (0x7f >> more);
    for _ in 0..more {
        n = n << 8 | byte()? as u64;
    }
    Some((id, n))
}

/// Части картинки PGS: вид и содержимое.
fn segments(b: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut i = 0;
    std::iter::from_fn(move || {
        let (k, n) = (*b.get(i)?, be16(b, i + 1)?);
        let s = b.get(i + 3..i + 3 + n)?;
        i += 3 + n;
        Some((k, s))
    })
}

fn pack(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    [b, g, r, 255.0].map(|v| (v.clamp(0.0, 255.0) * a).round() as u8)
}

fn pgs(all: &[Vec<u8>], hd: bool) -> Option<Vec<Pic>> {
    let (mut colors, mut shapes, mut now) = (HashMap::<u8, [[u8; 4]; 256]>::new(), HashMap::<usize, (usize, usize, Vec<u8>)>::new(), None);
    let (kr, kb) = if hd { (0.2126, 0.0722) } else { (0.299, 0.114) };
    for b in all {
        for (kind, s) in segments(b) {
            match kind {
                0x14 if s.len() >= 2 => {
                    let p = colors.entry(s[0]).or_insert([[0; 4]; 256]);
                    for c in s[2..].chunks_exact(5) {
                        let (y, cr, cb) = ((c[1] as f32 - 16.0) * 255.0 / 219.0, (c[2] as f32 - 128.0) * 255.0 / 224.0, (c[3] as f32 - 128.0) * 255.0 / 224.0);
                        let (r, b) = (y + cr * 2.0 * (1.0 - kr), y + cb * 2.0 * (1.0 - kb));
                        let g = (y - kr * r - kb * b) / (1.0 - kr - kb);
                        p[c[0] as usize] = pack(r, g, b, c[4] as f32 / 255.0);
                    }
                }
                // Большая картинка идёт несколькими частями.
                0x15 if s.len() >= 4 => {
                    let id = be16(s, 0)?;
                    if s[3] & 0x80 != 0 {
                        shapes.insert(id, (be16(s, 7)?, be16(s, 9)?, s.get(11..)?.to_vec()));
                    } else if let Some(o) = shapes.get_mut(&id) {
                        o.2.extend_from_slice(&s[4..]);
                    }
                }
                0x16 => now = Some(s),
                _ => {}
            }
        }
    }
    let p = now?;
    let clear = [[0; 4]; 256];
    let colors = colors.get(p.get(9)?).unwrap_or(&clear);
    let (mut v, mut i) = (vec![], 11);
    for _ in 0..*p.get(10)? {
        let (id, flags, x, y) = (be16(p, i)?, *p.get(i + 3)?, be16(p, i + 4)?, be16(p, i + 6)?);
        i += 8;
        let cut = if flags & 0x80 != 0 {
            i += 8;
            Some((be16(p, i - 8)?, be16(p, i - 6)?, be16(p, i - 4)?, be16(p, i - 2)?))
        } else {
            None
        };
        let Some((w, h, rle)) = shapes.get(&id).filter(|s| s.0 * s.1 > 0 && s.0 * s.1 <= 1 << 24) else { continue };
        let mut px = unpack(rle, *w, *h, colors);
        let (mut w, mut h) = (*w, *h);
        if let Some((cx, cy, cw, ch)) = cut {
            let (cx, cy) = (cx.min(w), cy.min(h));
            let (cw, ch) = (cw.min(w - cx), ch.min(h - cy));
            px = (cy..cy + ch).flat_map(|r| px[(r * w + cx) * 4..(r * w + cx + cw) * 4].to_vec()).collect();
            (w, h) = (cw, ch);
        }
        if w * h > 0 {
            v.push(Pic { x: x as f32, y: y as f32, w: w as u32, h: h as u32, px });
        }
    }
    Some(v)
}

fn unpack(b: &[u8], w: usize, h: usize, colors: &[[u8; 4]; 256]) -> Vec<u8> {
    let mut px = vec![0; w * h * 4];
    let (mut x, mut y, mut i) = (0, 0, 0);
    let mut next = || {
        i += 1;
        b.get(i - 1).copied()
    };
    while y < h {
        let Some(a) = next() else { break };
        let (n, c) = if a != 0 {
            (1, a)
        } else {
            let Some(f) = next() else { break };
            if f == 0 {
                (x, y) = (0, y + 1);
                continue;
            }
            let mut n = f as usize & 0x3f;
            if f & 0x40 != 0 {
                n = n << 8 | next().unwrap_or(0) as usize;
            }
            (n, if f & 0x80 != 0 { next().unwrap_or(0) } else { 0 })
        };
        let n = n.min(w - x);
        px[(y * w + x) * 4..(y * w + x + n) * 4].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&colors[c as usize]));
        x += n;
    }
    px
}

#[derive(Default)]
struct Control {
    start: f64,
    stop: Option<f64>,
    colors: [u8; 4],
    alpha: [u8; 4],
    /// Левый, правый, верхний и нижний край.
    area: [usize; 4],
    rows: [usize; 2],
}

/// Команды картинки DVD.
fn control(b: &[u8]) -> Option<Control> {
    let mut c = Control::default();
    let mut at = be16(b, 2)?;
    for _ in 0..32 {
        let (t, next) = (be16(b, at)? as f64 * 1024.0 / 90000.0, be16(b, at + 2)?);
        let mut i = at + 4;
        while let Some(k) = b.get(i) {
            i += 1;
            let nib = |i: usize| Some([b.get(i + 1)? & 15, b.get(i + 1)? >> 4, b.get(i)? & 15, b.get(i)? >> 4]);
            match k {
                0 | 1 => c.start = t,
                2 => c.stop = Some(t),
                3 => (c.colors, i) = (nib(i)?, i + 2),
                4 => (c.alpha, i) = (nib(i)?, i + 2),
                5 => {
                    let (x, y) = (be24(b, i)?, be24(b, i + 3)?);
                    (c.area, i) = ([x >> 12, x & 0xfff, y >> 12, y & 0xfff], i + 6);
                }
                6 => (c.rows, i) = ([be16(b, i)?, be16(b, i + 2)?], i + 4),
                // Смена цвета внутри строк: пропускаем.
                7 => i += be16(b, i)?,
                _ => break,
            }
        }
        if next <= at {
            break;
        }
        at = next;
    }
    let [l, r, t, d] = c.area;
    (r >= l && d >= t && c.rows[0] > 0).then_some(c)
}

fn dvd(b: &[u8], colors: &[u32; 16]) -> Option<Pic> {
    let c = control(b)?;
    let [l, r, t, d] = c.area;
    let (w, h) = (r - l + 1, d - t + 1);
    let paint: [[u8; 4]; 4] = std::array::from_fn(|i| {
        // Без палитры в файле: белые буквы с чёрной обводкой.
        let v = if colors.iter().all(|c| *c == 0) { [0, 0xffffff, 0, 0x808080][i] } else { colors[c.colors[i] as usize] };
        pack((v >> 16) as f32, (v >> 8 & 255) as f32, (v & 255) as f32, c.alpha[i] as f32 / 15.0)
    });
    let mut px = vec![0; w * h * 4];
    for (odd, from) in c.rows.into_iter().enumerate() {
        let mut i = from * 2;
        let nib = |i: &mut usize| {
            let v = *b.get(*i / 2)?;
            *i += 1;
            Some(if *i % 2 == 1 { v >> 4 } else { v & 15 } as usize)
        };
        'rows: for y in (odd..h).step_by(2) {
            let mut x = 0;
            while x < w {
                let mut v = 0;
                for less in [4, 16, 64, 0] {
                    let Some(n) = nib(&mut i) else { break 'rows };
                    v = v << 4 | n;
                    if v >= less {
                        break;
                    }
                }
                let n = if v >> 2 == 0 { w - x } else { (v >> 2).min(w - x) };
                px[(y * w + x) * 4..(y * w + x + n) * 4].chunks_exact_mut(4).for_each(|p| p.copy_from_slice(&paint[v & 3]));
                x += n;
            }
            // Строка начинается с целого байта.
            i += i % 2;
        }
    }
    Some(Pic { x: l as f32, y: t as f32, w: w as u32, h: h as u32, px })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(id: &[u8], b: &[u8]) -> Vec<u8> {
        [id, &(0x1000_0000u32 | b.len() as u32).to_be_bytes(), b].concat()
    }
    fn seg(k: u8, b: &[u8]) -> Vec<u8> {
        [&[k][..], &(b.len() as u16).to_be_bytes(), b].concat()
    }
    fn block(ms: i16, b: &[u8]) -> Vec<u8> {
        el(&[0xA3], &[&[0x81][..], &ms.to_be_bytes(), &[0x80], b].concat())
    }
    fn mkv(codec: &str, private: &str, blocks: &[Vec<u8>]) -> Vec<u8> {
        let track = el(&[0xAE], &[el(&[0x86], codec.as_bytes()), el(&[0x63, 0xA2], private.as_bytes())].concat());
        // Длины сегмента и кластера неизвестны, как в потоке ffmpeg.
        let open = [0x01, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff];
        [&[0x18, 0x53, 0x80, 0x67][..], &open, &el(&[0x16, 0x54, 0xAE, 0x6B], &track), &[0x1F, 0x43, 0xB6, 0x75], &open, &el(&[0xE7], &[10, 0]), &blocks.concat()].concat()
    }

    #[test]
    fn reads_bluray() {
        let pcs = |state: u8, n: u8| {
            let mut v = vec![7, 128, 4, 56, 0x10, 0, 1, state, 0, 0, n];
            if n > 0 {
                v.extend([0, 1, 0, 0, 0, 100, 3, 0]);
            }
            seg(0x16, &v)
        };
        let colors = seg(0x14, &[0, 0, 1, 235, 128, 128, 255, 2, 16, 128, 128, 255]);
        // Две строки по четыре точки: две белых, две чёрных; затем четыре пустых.
        let shape = seg(0x15, &[0, 1, 0, 0xC0, 0, 0, 14, 0, 4, 0, 2, 1, 1, 0, 0x82, 2, 0, 0, 0, 4, 0, 0]);
        let end = seg(0x80, &[]);
        let one = [pcs(0x80, 1), colors, shape, end.clone()].concat();
        let two = [pcs(0, 1), end.clone()].concat();
        let f = mkv("S_HDMV/PGS", "", &[block(1000, &one), block(2000, &two), block(3000, &[pcs(0, 0), end].concat())]);
        let mut seen = 0;
        let p = Pics::read(&f[..], |_| seen += 1).unwrap();
        assert_eq!((seen, p.canvas(), p.stretched()), (1, (1920.0, 1080.0), false));
        assert_eq!([3.0, 3.6, 4.6, 5.6].map(|t| p.at(t)), [None, Some(0), Some(1), None]);
        assert_eq!(([p.near(3.6, 1), p.near(4.6, -1), p.near(4.6, 1)].map(|t| t.map(|t| (t * 100.0).round()))), [Some(456.0), Some(456.0), None]);
        // Вторая картинка пользуется тем, что было в первой.
        for i in 0..2 {
            let v = p.show(i);
            assert_eq!((v.len(), v[0].x, v[0].y, v[0].w, v[0].h), (1, 100.0, 768.0, 4, 2));
            assert_eq!(v[0].px[..16], [255, 255, 255, 255, 255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 0, 255]);
            assert!(v[0].px[16..].iter().all(|b| *b == 0));
        }
        for n in 0..f.len() {
            if let Some(p) = Pics::read(&f[..n], |_| {}) {
                p.show(0);
            }
        }
    }

    #[test]
    fn reads_dvd() {
        // Две строки по четыре точки: верхняя цветом 1, нижняя цветом 2.
        let mut b = vec![0, 0, 0, 6, 0x11, 0x12];
        b.extend([0, 0, 0, 30, 3, 0x32, 0x10, 4, 0xff, 0xf0, 5, 0, 0x20, 5, 0, 0x30, 4, 6, 0, 4, 0, 5, 1, 0xff]);
        b.extend([0, 88, 0, 30, 2, 0xff]);
        let palette = "size: 720x576\npalette: 000000, ff0000, 00ff00, 0000ff\n";
        let f = mkv("S_VOBSUB", palette, &[block(0, &b)]);
        let p = Pics::read(&f[..], |_| {}).unwrap();
        assert_eq!((p.canvas(), p.stretched(), p.at(2.6), p.at(3.7)), ((720.0, 576.0), true, Some(0), None));
        let v = p.show(0);
        assert_eq!((v[0].x, v[0].y, v[0].w, v[0].h), (2.0, 3.0, 4, 2));
        assert_eq!((&v[0].px[..4], &v[0].px[16..20]), (&[0u8, 0, 255, 255][..], &[0u8, 255, 0, 255][..]));
        for n in 0..b.len() {
            let _ = (control(&b[..n]), dvd(&b[..n], &[0; 16]));
        }
    }
}
