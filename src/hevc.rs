//! HEVC (H.265): разбор заголовков и учёт опорных кадров. Сами кадры декодирует видеокарта.
//! Профили Main и Main 10: 8 или 10 бит, 4:2:0.

use crate::bits::{Bits, Look};
use crate::hard::{Codec, Plan, Slot, raw};
use std::collections::BTreeMap;

const INTRA: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 16, 17, 16, 17, 18, 17, 18, 18, 17, 18, 21, 19, 20, 21, 20, 19, 21, 24, 22, 22, 24, 24, 22, 22, 24, 25, 25, 27, 30, 27, 25, 25, 29, 31, 35, 35, 31, 29, 36, 41, 44, 41, 36, 47, 54, 54, 47,
    65, 70, 65, 88, 88, 115,
];
const INTER: [u8; 64] = [
    16, 16, 16, 16, 16, 16, 16, 16, 16, 16, 17, 17, 17, 17, 17, 18, 18, 18, 18, 18, 18, 20, 20, 20, 20, 20, 20, 20, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 28, 28, 28, 28, 28, 28, 33, 33, 33, 33, 33, 41, 41, 41, 41,
    54, 54, 54, 71, 71, 91,
];

/// Матрицы квантования в порядке записи и их первые числа.
#[derive(Clone, PartialEq)]
struct Matrix {
    v: [[[u8; 64]; 6]; 4],
    dc: [[u8; 6]; 4],
}

impl Matrix {
    fn usual() -> Matrix {
        let big = std::array::from_fn(|i| if i < 3 { INTRA } else { INTER });
        Matrix { v: [[[16; 64]; 6], big, big, big], dc: [[16; 6]; 4] }
    }
    fn read(b: &mut Bits) -> Option<Matrix> {
        let mut m = Matrix::usual();
        for size in 0..4 {
            let step = if size == 3 { 3 } else { 1 };
            for i in (0..6).step_by(step) {
                if !b.bit() {
                    let d = (b.ue() as usize).min(9) * step;
                    if d > i {
                        return None;
                    }
                    // 0: обычная матрица, она уже на месте.
                    if d > 0 {
                        (m.v[size][i], m.dc[size][i]) = (m.v[size][i - d], m.dc[size][i - d]);
                    }
                    continue;
                }
                let mut next = 8;
                if size > 1 {
                    next = b.se().clamp(-7, 247) + 8;
                    m.dc[size][i] = next as u8;
                }
                for x in m.v[size][i].iter_mut().take(if size == 0 { 16 } else { 64 }) {
                    next = (next + b.se() + 256).rem_euclid(256);
                    *x = next as u8;
                }
            }
        }
        Some(m)
    }
    /// В том порядке, в каком его ждёт драйвер.
    fn bytes(&self) -> Vec<u8> {
        let mut o = vec![];
        self.v[0].iter().for_each(|l| o.extend(&l[..16]));
        self.v[1].iter().chain(&self.v[2]).for_each(|l| o.extend(l));
        o.extend(self.v[3][0]);
        o.extend(self.v[3][3]);
        o.extend(self.dc[2]);
        o.extend([self.dc[3][0], self.dc[3][3]]);
        o
    }
}

/// Набор опорных кадров: сдвиг порядка и нужен ли он этому кадру. Сначала прошлые, потом будущие.
#[derive(Clone, Default, PartialEq, Debug)]
struct Set {
    back: Vec<(i32, bool)>,
    ahead: Vec<(i32, bool)>,
}

impl Set {
    fn len(&self) -> usize {
        self.back.len() + self.ahead.len()
    }
    fn all(&self) -> Vec<(i32, bool)> {
        self.back.iter().chain(&self.ahead).copied().collect()
    }
    /// all: наборы, прочитанные раньше; head: набор из заголовка кадра, а не из общего списка.
    /// Второе число: длина образца, если набор записан как отличие от другого.
    fn read(b: &mut Bits, all: &[Set], head: bool) -> Option<(Set, usize)> {
        let mut s = Set::default();
        if !all.is_empty() && b.bit() {
            let d = if head { b.ue() as usize + 1 } else { 1 };
            let from = &all[all.len().checked_sub(d)?];
            let sign = b.bit();
            let shift = b.ue().min(1 << 15) as i32 + 1;
            let shift = if sign { -shift } else { shift };
            let v = from.all();
            let mut keep = vec![];
            for _ in 0..=v.len() {
                let used = b.bit();
                keep.push((used, used || b.bit()));
            }
            // Сам образец тоже опорный кадр, со сдвигом ноль.
            let mut new: Vec<(i32, bool)> = v.iter().map(|x| x.0).chain([0]).zip(&keep).filter(|(_, k)| k.1).map(|(p, k)| (p + shift, k.0)).collect();
            new.sort_by_key(|x| x.0.abs());
            s.back = new.iter().filter(|x| x.0 < 0).copied().collect();
            s.ahead = new.iter().filter(|x| x.0 > 0).copied().collect();
            return (s.len() <= 16 && !b.over()).then_some((s, v.len()));
        }
        let (n, m) = (b.ue(), b.ue());
        if n > 16 || m > 16 || n + m > 16 {
            return None;
        }
        let mut run = |n: u32, sign: i32| {
            let mut p = 0;
            (0..n)
                .map(|_| {
                    p += sign * (b.ue().min(1 << 15) as i32 + 1);
                    (p, b.bit())
                })
                .collect::<Vec<_>>()
        };
        s.back = run(n, -1);
        s.ahead = run(m, 1);
        (!b.over()).then_some((s, 0))
    }
}

#[derive(Clone, PartialEq)]
struct Sps {
    size: (u32, u32),
    part: (i32, i32, u32, u32),
    depth: u32,
    lsb_bits: u32,
    keep: u32,
    delay: u32,
    /// Размеры блоков, как их ждёт драйвер.
    blocks: [u8; 6],
    lists: Option<Matrix>,
    amp: bool,
    sao: bool,
    pcm: Option<[u32; 5]>,
    sets: Vec<Set>,
    long: Option<Vec<(u32, bool)>>,
    motion: bool,
    smooth: bool,
    look: Look,
}

/// None: такое видео пусть декодирует Windows.
fn sps(nal: &[u8]) -> Option<(u32, Sps)> {
    let mut b = Bits::new(nal, 2);
    b.u(4);
    let layers = b.u(3) as usize;
    b.bit();
    b.u(3);
    let profile = b.u(5);
    let fits = b.u(32);
    if !(1..=3).contains(&profile) && fits >> 28 & 7 == 0 {
        return None;
    }
    b.skip(48 + 8);
    let has: Vec<(bool, bool)> = (0..layers).map(|_| (b.bit(), b.bit())).collect();
    if layers > 0 {
        b.skip(2 * (8 - layers));
    }
    has.iter().for_each(|h| b.skip(88 * h.0 as usize + 8 * h.1 as usize));
    let id = b.ue();
    if b.ue() != 1 {
        return None;
    }
    let size = (b.ue(), b.ue());
    if !(8..=8192).contains(&size.0) || !(8..=8192).contains(&size.1) {
        return None;
    }
    let mut part = (0, 0, size.0, size.1);
    if b.bit() {
        let [l, r, t, d] = [0; 4].map(|_: u32| b.ue().min(4096) * 2);
        if l + r >= size.0 || t + d >= size.1 {
            return None;
        }
        part = (l as i32, t as i32, size.0 - l - r, size.1 - t - d);
    }
    let depth = b.ue().saturating_add(8);
    if b.ue().saturating_add(8) != depth || !(depth == 8 || depth == 10) {
        return None;
    }
    let lsb_bits = b.ue().saturating_add(4);
    let (mut keep, mut delay) = (0, 0);
    for _ in if b.bit() { 0 } else { layers }..=layers {
        (keep, delay) = (b.ue().saturating_add(1), b.ue());
        b.ue();
    }
    let blocks = [0; 6].map(|_: u8| b.ue().min(255) as u8);
    if blocks.iter().any(|v| *v > 5) || blocks[0] + blocks[1] > 3 {
        return None;
    }
    let mut lists = None;
    if b.bit() {
        lists = Some(if b.bit() { Matrix::read(&mut b)? } else { Matrix::usual() });
    }
    let (amp, sao) = (b.bit(), b.bit());
    let pcm = b.bit().then(|| [b.u(4), b.u(4), b.ue() & 3, b.ue() & 3, b.bit() as u32]);
    let n = b.ue() as usize;
    if n > 64 || lsb_bits > 16 || keep > 16 || delay > keep {
        return None;
    }
    let mut sets: Vec<Set> = vec![];
    for _ in 0..n {
        let s = Set::read(&mut b, &sets, false)?;
        sets.push(s.0);
    }
    let long = b.bit().then(|| (0..b.ue().min(33)).map(|_| (b.u(lsb_bits), b.bit())).collect());
    let (motion, smooth) = (b.bit(), b.bit());
    let look = if b.bit() { Look::read(&mut b) } else { Look::default() };
    if b.over() {
        return None;
    }
    Some((id, Sps { size, part, depth, lsb_bits, keep, delay, blocks, lists, amp, sao, pcm, sets, long, motion, smooth, look }))
}

#[derive(Clone)]
struct Pps {
    sps: u32,
    output: bool,
    extra: u32,
    active: [u32; 2],
    qp: i32,
    chroma: [i32; 2],
    tool: u32,
    picture: u32,
    tiles: Option<(Vec<u16>, Vec<u16>)>,
    depth: u32,
    edge: [i32; 2],
    merge: u32,
    lists: Option<Matrix>,
}

fn pps(nal: &[u8]) -> Option<(u32, Pps)> {
    let mut b = Bits::new(nal, 2);
    let (id, sps) = (b.ue(), b.ue());
    let (depend, output, extra) = (b.bit(), b.bit(), b.u(3));
    let (sign, cabac) = (b.bit() as u32, b.bit() as u32);
    let active = [b.ue(), b.ue()];
    let qp = b.se();
    let tool = (depend as u32) << 20 | (output as u32) << 21 | extra << 22 | sign << 25 | cabac << 26;
    let mut pic = b.bit() as u32 | (b.bit() as u32) << 1;
    let mut depth = 0;
    if b.bit() {
        pic |= 1 << 2;
        depth = b.ue();
    }
    let chroma = [b.se(), b.se()];
    for i in 3..7 {
        pic |= (b.bit() as u32) << i;
    }
    let tiled = b.bit();
    pic |= (tiled as u32) << 7 | (b.bit() as u32) << 8;
    let mut tiles = None;
    // Без плиток размер у них как бы одинаковый, и граница между ними не мешает.
    let mut even = true;
    let mut across = true;
    if tiled {
        let (c, r) = (b.ue(), b.ue());
        if c > 19 || r > 21 {
            return None;
        }
        even = b.bit();
        let mut run = |n: u32| (0..n).map(|_| if even { 0 } else { b.ue() as u16 }).collect::<Vec<u16>>();
        tiles = Some((run(c), run(r)));
        across = b.bit();
    }
    pic |= (even as u32) << 9 | (across as u32) << 10 | (b.bit() as u32) << 11;
    let mut edge = [0, 0];
    if b.bit() {
        pic |= (b.bit() as u32) << 12;
        if b.bit() {
            pic |= 1 << 13;
        } else {
            edge = [b.se(), b.se()];
        }
    }
    let lists = if b.bit() { Some(Matrix::read(&mut b)?) } else { None };
    pic |= (b.bit() as u32) << 14;
    let merge = b.ue();
    pic |= (b.bit() as u32) << 15;
    if b.over() || active.iter().any(|n| *n > 15) {
        return None;
    }
    Some((id, Pps { sps, output, extra, active, qp, chroma, tool, picture: pic, tiles, depth, edge, merge, lists }))
}

struct Frame {
    slot: Slot,
    poc: i32,
    long: bool,
}

#[derive(Default)]
pub struct Hevc {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
    now: Option<Sps>,
    refs: Vec<Frame>,
    /// Старшая и младшая часть порядка у прошлого кадра нижнего слоя.
    last: (i32, i32),
    started: bool,
    /// После этого ключевого кадра ведущие кадры показать нельзя: их опорные остались до него.
    cut: bool,
    light: [Option<u32>; 2],
}

struct Slice {
    pps: u32,
    output: bool,
    lsb: i32,
    set: Set,
    /// Опорный набор из заголовка кадра: длина образца и сколько битов занял.
    own: Option<(usize, usize)>,
    /// Долгие опорные: порядок, весь ли он известен, нужен ли кадру.
    long: Vec<(i32, bool, bool)>,
}

impl Hevc {
    fn learn(&mut self, n: &[u8]) -> bool {
        match n[0] >> 1 & 63 {
            33 => sps(n).map(|(i, s)| self.sps.insert(i, s)).is_some(),
            34 => pps(n).map(|(i, p)| self.pps.insert(i, p)).is_some(),
            39 => {
                self.sei(n);
                true
            }
            _ => true,
        }
    }

    /// Яркость фильма в HDR.
    fn sei(&mut self, n: &[u8]) {
        let mut b = Bits::new(n, 2);
        while b.more() {
            let mut run = || {
                let mut v = 0;
                loop {
                    let x = b.u(8);
                    v += x;
                    if x != 255 {
                        return v;
                    }
                }
            };
            let (kind, len) = (run(), run() as usize);
            let end = b.pos() + len * 8;
            if kind == 144 {
                self.light[0] = Some(b.u(16)).filter(|v| *v > 0);
            } else if kind == 137 {
                b.skip(128);
                self.light[1] = Some(b.u(32) / 10000).filter(|v| *v > 0);
            }
            if end <= b.pos() && len > 24 || b.over() {
                return;
            }
            b.skip(end.saturating_sub(b.pos()));
        }
    }

    fn slice(&self, n: &[u8]) -> Option<Slice> {
        let kind = n[0] >> 1 & 63;
        let mut b = Bits::new(n, 2);
        b.bit();
        if (16..24).contains(&kind) {
            b.bit();
        }
        let id = b.ue();
        let p = self.pps.get(&id)?;
        let s = self.sps.get(&p.sps)?;
        b.skip(p.extra as usize);
        b.ue();
        let output = !p.output || b.bit();
        let mut k = Slice { pps: id, output, lsb: 0, set: Set::default(), own: None, long: vec![] };
        if kind == 19 || kind == 20 {
            return Some(k);
        }
        k.lsb = b.u(s.lsb_bits) as i32;
        if !b.bit() {
            let at = b.pos();
            let (set, from) = Set::read(&mut b, &s.sets, true)?;
            k.set = set;
            k.own = Some((from, b.pos() - at));
        } else {
            let bits = usize::BITS - s.sets.len().saturating_sub(1).leading_zeros();
            k.set = s.sets.get(b.u(bits) as usize)?.clone();
        }
        if let Some(l) = &s.long {
            let ready = if l.is_empty() { 0 } else { b.ue() };
            let more = b.ue();
            if ready > 32 || more > 32 {
                return None;
            }
            let mut cycle = 0;
            for i in 0..ready + more {
                let (lsb, used) = if i < ready { *l.get(b.u(usize::BITS - (l.len() - 1).leading_zeros()) as usize)? } else { (b.u(s.lsb_bits), b.bit()) };
                let full = b.bit();
                let d = if full { b.ue().min(1 << 20) as i32 } else { 0 };
                cycle = if i == 0 || i == ready { d } else { cycle + d };
                k.long.push((if full { lsb as i32 - (cycle << s.lsb_bits) } else { lsb as i32 }, full, used));
            }
        }
        (!b.over()).then_some(k)
    }
}

impl Codec for Hevc {
    fn head(&mut self, nals: &[&[u8]]) -> Option<()> {
        nals.iter().all(|n| self.learn(n)).then_some(())
    }

    fn flush(&mut self) {
        self.refs.clear();
        self.started = false;
    }

    fn plan(&mut self, nals: &[&[u8]], _clean: bool) -> Option<Plan> {
        let mut first: Option<(Slice, u8, u8)> = None;
        let (mut parts, mut intra) = (vec![], true);
        for (i, n) in nals.iter().enumerate() {
            let (kind, layer) = (n[0] >> 1 & 63, (n[0] & 1) << 5 | n[1] >> 3);
            if layer > 0 {
                continue;
            }
            if kind > 21 {
                if kind == 36 {
                    self.started = false;
                } else if !self.learn(n) {
                    return None;
                }
                continue;
            }
            if n[2] & 0x80 != 0 {
                if first.replace((self.slice(n)?, kind, n[1] & 7)).is_some() {
                    return None;
                }
            }
            intra &= (16..22).contains(&kind);
            parts.push(i);
        }
        let mut plan = Plan { parts, ..Plan::default() };
        let Some((k, kind, layer)) = first else {
            plan.parts.clear();
            return Some(plan);
        };
        let irap = (16..24).contains(&kind);
        let new = irap && (kind < 21 || !self.started);
        if !self.started && !irap {
            plan.parts.clear();
            return Some(plan);
        }
        if irap {
            self.cut = new;
        }
        self.started = true;
        // Ведущие кадры опираются на то, чего нет.
        if self.cut && (kind == 8 || kind == 9) {
            plan.parts.clear();
            return Some(plan);
        }
        let p = self.pps[&k.pps].clone();
        let s = self.sps.get(&p.sps)?.clone();
        plan.fresh = new;
        if self.now.as_ref() != Some(&s) {
            if !irap {
                return None;
            }
            plan.fresh = true;
        }
        self.now = Some(s.clone());

        let round = 1 << s.lsb_bits;
        let msb = if new {
            0
        } else if k.lsb < self.last.1 && self.last.1 - k.lsb >= round / 2 {
            self.last.0 + round
        } else if k.lsb > self.last.1 && k.lsb - self.last.1 > round / 2 {
            self.last.0 - round
        } else {
            self.last.0
        };
        let poc = msb + k.lsb;
        if layer == 1 && !(6..10).contains(&kind) && (kind > 15 || kind % 2 == 1) {
            self.last = (msb, k.lsb);
        }
        if plan.fresh {
            self.refs.clear();
        }
        // Какие кадры остаются и какие нужны сейчас: прошлые, будущие, долгие.
        let mut lists: [Vec<i32>; 3] = Default::default();
        let mut keep: Vec<(i32, bool)> = vec![];
        for (i, (d, used)) in k.set.back.iter().map(|x| (0, x)).chain(k.set.ahead.iter().map(|x| (1, x))).map(|(i, x)| (i, *x)) {
            keep.push((poc + d, false));
            if used {
                lists[i].push(poc + d);
            }
        }
        for (v, full, used) in &k.long {
            let find = if *full { Some(poc - k.lsb + v) } else { self.refs.iter().find(|f| f.poc & (round - 1) == *v).map(|f| f.poc) };
            let at = find.unwrap_or(*v);
            keep.push((at, true));
            if *used {
                lists[2].push(at);
            }
        }
        self.refs.retain_mut(|f| {
            let k = keep.iter().find(|k| k.0 == f.poc);
            f.long |= k.is_some_and(|k| k.1);
            k.is_some()
        });
        // Пропавший опорный кадр заменяем ближайшим.
        for (l, v) in lists.iter().enumerate() {
            for p in v {
                if !self.refs.iter().any(|f| f.poc == *p)
                    && let Some(near) = self.refs.iter().min_by_key(|f| (f.poc - p).abs()).map(|f| f.slot.clone())
                {
                    self.refs.push(Frame { slot: near, poc: *p, long: l == 2 });
                }
            }
        }
        self.refs.truncate(15);

        let mut w: Vec<u8> = Vec::with_capacity(232);
        let unit = 3 + s.blocks[0] as u32;
        let up = |v: u32| (v + (1 << unit) - 1) >> unit;
        raw(&mut w, &[up(s.size.0) as u16, up(s.size.1) as u16]);
        raw(&mut w, &[(1 | (s.depth - 8) << 3 | (s.depth - 8) << 6 | (s.lsb_bits - 4) << 9) as u16]);
        plan.current = w.len();
        w.extend([0, s.keep as u8 - 1]);
        w.extend(s.blocks);
        w.extend([s.sets.len() as u8, s.long.as_ref().map_or(0, Vec::len) as u8, p.active[0] as u8, p.active[1] as u8, p.qp as i8 as u8]);
        let (from, bits) = k.own.unwrap_or_default();
        w.push(from as u8);
        raw(&mut w, &[bits as u16, 0]);
        let mut tool = p.tool | s.lists.is_some() as u32 | (s.amp as u32) << 1 | (s.sao as u32) << 2;
        if let Some([y, c, min, more, off]) = s.pcm {
            tool |= 1 << 3 | y << 4 | c << 8 | min << 12 | more << 14 | off << 16;
        }
        tool |= (s.long.is_some() as u32) << 17 | (s.motion as u32) << 18 | (s.smooth as u32) << 19;
        let idr = kind == 19 || kind == 20;
        raw(&mut w, &[tool, p.picture | (irap as u32) << 16 | (idr as u32) << 17 | (intra as u32) << 18]);
        w.extend([p.chroma[0] as i8 as u8, p.chroma[1] as i8 as u8]);
        let (mut c, mut r) = p.tiles.clone().unwrap_or_default();
        if p.picture >> 9 & 1 == 1 {
            // Одинаковые плитки: размеры считаем сами.
            let big = 3 + s.blocks[0] as u32 + s.blocks[1] as u32;
            for (v, side) in [(&mut c, s.size.0), (&mut r, s.size.1)] {
                let (all, n) = (side.div_ceil(1 << big), v.len() as u32 + 1);
                v.iter_mut().zip(0..).for_each(|(x, i)| *x = ((i + 1) * all / n - i * all / n).saturating_sub(1) as u16);
            }
        }
        w.extend([c.len() as u8, r.len() as u8]);
        let fill = |v: &[u16], n: usize| (0..n).map(|i| v.get(i).copied().unwrap_or(0)).collect::<Vec<u16>>();
        raw(&mut w, &fill(&c, 19));
        raw(&mut w, &fill(&r, 21));
        w.extend([p.depth as u8, p.edge[0] as i8 as u8, p.edge[1] as i8 as u8, p.merge as u8]);
        raw(&mut w, &[poc]);
        w.extend((0..15).map(|i| self.refs.get(i).map_or(255, |f| f.slot.layer() as u8 | (f.long as u8) << 7)));
        w.push(0);
        raw(&mut w, &(0..15).map(|i| self.refs.get(i).map_or(0, |f| f.poc)).collect::<Vec<i32>>());
        for v in &lists {
            w.extend((0..8).map(|i| v.get(i).and_then(|p| self.refs.iter().position(|f| f.poc == *p)).map_or(255, |i| i as u8)));
        }
        raw(&mut w, &[0u16, 0]);
        plan.number = w.len();
        raw(&mut w, &[0u32]);
        plan.params = w;
        if s.lists.is_some() {
            plan.matrix = p.lists.as_ref().or(s.lists.as_ref()).unwrap().bytes();
        }
        plan.uses = self.refs.iter().map(|r| r.slot.clone()).collect();
        plan.poc = poc;
        plan.show = k.output;
        plan.delay = s.delay as usize;
        plan.keep = s.keep as usize;
        plan.size = s.size;
        plan.part = s.part;
        plan.look = s.look;
        plan.ten = s.depth == 10;
        plan.light = self.light[0].or(self.light[1]);
        plan.stays = true;
        self.refs.push(Frame { slot: Slot::default(), poc, long: false });
        Some(plan)
    }

    fn placed(&mut self, slot: &Slot) {
        if let Some(f) = self.refs.last_mut() {
            f.slot = slot.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bits::split;
    use crate::h264::H264;

    const HEAD: &str = "00000001 40010c01ffff022000000300900000030000030096959809 00000001 420101022000000300900000030000030096a001e020021c4d96566924caf0168080000003008000000f04 00000001 4401c172b46240";
    const SLICE: [&str; 3] = ["00000001 2601af1e80", "00000001 0201d0294be10c20c0221e11f81c28567", "00000001 0201e0649d7820e0221c0b382e823c0f76"];
    const HEAD4: &str = "000001 67640028acd940780227e5c04400000300040000030 0f03c60c658 000001 68ef86f2c0";
    const SLICE4: [&str; 3] = ["000001 65888400", "00000001 419a22189fff646048d423c75722706928f2be44", "00000001 019e4144fff359ec13347faa4fd19af86ceac984"];

    fn bytes(s: &str) -> Vec<u8> {
        let v: Vec<u8> = s.bytes().filter_map(|c| (c as char).to_digit(16).map(|d| d as u8)).collect();
        v.chunks_exact(2).map(|c| c[0] << 4 | c[1]).collect()
    }

    /// Испорченный файл не должен закрывать плеер.
    #[test]
    fn survives_damage() {
        let mut seed = 1u32;
        let mut dice = |n: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % n
        };
        for i in 0..60_000 {
            let hevc = i % 2 == 0;
            let mut c: Box<dyn Codec> = if hevc { Box::new(Hevc::default()) } else { Box::new(H264::default()) };
            let (head, parts) = if hevc { (HEAD, SLICE) } else { (HEAD4, SLICE4) };
            let spoil = |s: &str, dice: &mut dyn FnMut(usize) -> usize| {
                let mut v = bytes(s);
                for _ in 0..dice(4) {
                    let n = dice(v.len());
                    v[n] ^= 1 << dice(8);
                }
                if dice(9) == 0 {
                    v.truncate(dice(v.len()));
                }
                v
            };
            let h = spoil(head, &mut dice);
            c.flush();
            let _ = c.head(&split(&h));
            for k in 0..12 {
                let v = spoil(parts[if k == 0 { 0 } else { 1 + dice(2) }], &mut dice);
                if let Some(p) = c.plan(&split(&v), k == 0)
                    && !p.parts.is_empty()
                {
                    assert_eq!(p.params.len(), if hevc { 232 } else { 1040 });
                    assert!(p.keep <= 16 && p.delay <= p.keep && p.number + 4 <= p.params.len());
                    if p.stays {
                        c.placed(&Slot::default());
                    }
                }
            }
        }
    }

    #[test]
    fn reads_head() {
        let mut c = Hevc::default();
        assert!(c.head(&split(&bytes(HEAD))).is_some());
        let s = c.sps.values().next().unwrap();
        assert_eq!((s.size, s.depth, s.keep), ((3840, 2160), 10, 5));
        let p = c.plan(&split(&bytes(SLICE[0])), true).unwrap();
        assert_eq!((p.poc, p.ten, p.fresh, p.matrix.len()), (0, true, true, 0));
    }

    #[test]
    fn reads_sets() {
        // Два прошлых кадра и один будущий: 1 (2) 011, 1 010, затем сдвиги.
        let mut b = Bits::new(&[0b011_010_1_1, 0b010_1_1_1_00], 0);
        let (s, _) = Set::read(&mut b, &[], false).unwrap();
        assert_eq!(s, Set { back: vec![(-1, true), (-3, true)], ahead: vec![(1, true)] });
    }
}
