//! H.264: разбор заголовков и учёт опорных кадров. Сами кадры декодирует видеокарта.
//! Только то, что бывает в обычных фильмах: 8 бит, 4:2:0, без чересстрочности.

use crate::bits::{Bits, Look};
use crate::hard::{Codec, Plan, Slot, raw};
use std::collections::BTreeMap;

const INTRA4: [u8; 16] = [6, 13, 13, 20, 20, 20, 28, 28, 28, 28, 32, 32, 32, 37, 37, 42];
const INTER4: [u8; 16] = [10, 14, 14, 20, 20, 20, 24, 24, 24, 24, 27, 27, 27, 30, 30, 34];
const INTRA8: [u8; 64] = [
    6, 10, 10, 13, 11, 13, 16, 16, 16, 16, 18, 18, 18, 18, 18, 23, 23, 23, 23, 23, 23, 25, 25, 25, 25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 27, 27, 29, 29, 29, 29, 29, 29, 29, 31, 31, 31, 31, 31, 31, 33, 33, 33, 33, 33, 36, 36, 36, 36,
    38, 38, 38, 40, 40, 42,
];
const INTER8: [u8; 64] = [
    9, 13, 13, 15, 13, 15, 17, 17, 17, 17, 19, 19, 19, 19, 19, 21, 21, 21, 21, 21, 21, 22, 22, 22, 22, 22, 22, 22, 24, 24, 24, 24, 24, 24, 24, 24, 25, 25, 25, 25, 25, 25, 25, 27, 27, 27, 27, 27, 27, 28, 28, 28, 28, 28, 30, 30, 30, 30,
    32, 32, 32, 33, 33, 35,
];

/// Матрицы квантования в порядке записи.
#[derive(Clone, Copy, PartialEq)]
#[repr(C)]
struct Matrix {
    small: [[u8; 16]; 6],
    big: [[u8; 64]; 2],
}

const FLAT: Matrix = Matrix { small: [[16; 16]; 6], big: [[16; 64]; 2] };
const USUAL: Matrix = Matrix { small: [INTRA4, INTRA4, INTRA4, INTER4, INTER4, INTER4], big: [INTRA8, INTER8] };

#[derive(Clone, PartialEq)]
enum List {
    /// Не записана: берётся соседняя или заданная выше.
    Same,
    Usual,
    Own(Vec<u8>),
}

fn lists(b: &mut Bits, n: usize) -> Vec<List> {
    (0..n)
        .map(|i| {
            if !b.bit() {
                return List::Same;
            }
            let (mut last, mut next) = (8i32, 8i32);
            let mut v = vec![0u8; if i < 6 { 16 } else { 64 }];
            for (j, x) in v.iter_mut().enumerate() {
                if next != 0 {
                    next = (last + b.se() + 256) % 256;
                    if j == 0 && next == 0 {
                        return List::Usual;
                    }
                }
                last = if next == 0 { last } else { next };
                *x = last as u8;
            }
            List::Own(v)
        })
        .collect()
}

fn matrix(v: &[List], base: &Matrix) -> Matrix {
    let mut m = *base;
    for i in 0..6 {
        m.small[i] = match v.get(i) {
            Some(List::Own(x)) => x[..].try_into().unwrap(),
            Some(List::Usual) => USUAL.small[i],
            _ if i % 3 > 0 => m.small[i - 1],
            _ => base.small[i],
        };
    }
    for i in 0..2 {
        m.big[i] = match v.get(6 + i) {
            Some(List::Own(x)) => x[..].try_into().unwrap(),
            Some(List::Usual) => USUAL.big[i],
            _ => base.big[i],
        };
    }
    m
}

#[derive(Clone, PartialEq)]
struct Sps {
    level: u32,
    fn_bits: u32,
    poc_type: u32,
    lsb_bits: u32,
    zero_delta: bool,
    non_ref: i32,
    cycle: Vec<i32>,
    refs: u32,
    gaps: bool,
    mbs: (u32, u32),
    direct8: bool,
    part: (i32, i32, u32, u32),
    lists: Option<Vec<List>>,
    look: Look,
    /// Сколько кадров держит декодер и на сколько кадров порядок показа может отстать.
    keep: usize,
    delay: usize,
}

fn hrd(b: &mut Bits) {
    let n = b.ue().min(31);
    b.u(8);
    for _ in 0..=n {
        (b.ue(), b.ue(), b.bit());
    }
    b.u(20);
}

/// None: такое видео пусть декодирует Windows.
fn sps(nal: &[u8]) -> Option<(u32, Sps)> {
    let mut b = Bits::new(nal, 1);
    let profile = b.u(8);
    b.u(8);
    let level = b.u(8);
    let id = b.ue();
    let mut own = None;
    if ![66, 77, 88, 100].contains(&profile) {
        return None;
    }
    if profile == 100 {
        // 4:2:0, 8 бит, без режима без потерь.
        if b.ue() != 1 || b.ue() != 0 || b.ue() != 0 || b.bit() {
            return None;
        }
        own = b.bit().then(|| lists(&mut b, 8));
    }
    let fn_bits = b.ue().saturating_add(4);
    let poc_type = b.ue();
    let (mut lsb_bits, mut zero_delta, mut non_ref, mut cycle) = (4, false, 0, vec![]);
    match poc_type {
        0 => lsb_bits = b.ue().saturating_add(4),
        1 => {
            zero_delta = b.bit();
            non_ref = b.se();
            b.se();
            cycle = (0..b.ue().min(255)).map(|_| b.se()).collect();
        }
        2 => {}
        _ => return None,
    }
    let refs = b.ue();
    let gaps = b.bit();
    let mbs = (b.ue().saturating_add(1), b.ue().saturating_add(1));
    // Чересстрочное видео: поля собирает Windows.
    if !b.bit() {
        return None;
    }
    let direct8 = b.bit();
    let mut part = (0, 0, mbs.0.saturating_mul(16), mbs.1.saturating_mul(16));
    if fn_bits > 16 || lsb_bits > 16 || refs > 16 || part.2 > 8192 || part.3 > 8192 {
        return None;
    }
    if b.bit() {
        let [l, r, t, d] = [0; 4].map(|_: u32| b.ue().min(4096) * 2);
        if l + r >= part.2 || t + d >= part.3 {
            return None;
        }
        part = (l as i32, t as i32, part.2 - l - r, part.3 - t - d);
    }
    let room = match level {
        0..=10 => 396,
        11 => 900,
        12..=20 => 2376,
        21 => 4752,
        22..=30 => 8100,
        31 => 18000,
        32 => 20480,
        40 | 41 => 32768,
        42 => 34816,
        50 => 110400,
        _ => 184320,
    };
    let mut keep = (room / (mbs.0 * mbs.1)).clamp(1, 16);
    // Без B-кадров порядок показа совпадает с порядком записи.
    let mut delay = if profile == 66 || poc_type == 2 { 0 } else { keep };
    let mut look = Look::default();
    if b.bit() {
        look = Look::read(&mut b);
        if b.bit() {
            b.skip(65);
        }
        let (x, y) = (b.bit().then(|| hrd(&mut b)), b.bit().then(|| hrd(&mut b)));
        if x.or(y).is_some() {
            b.bit();
        }
        b.bit();
        if b.bit() {
            b.bit();
            for _ in 0..4 {
                b.ue();
            }
            let (d, k) = (b.ue(), b.ue());
            if !b.over() && d <= k && k <= 16 {
                (delay, keep) = (d, k);
            }
        }
    }
    let keep = keep.max(refs).max(1) as usize;
    let s = Sps { level, fn_bits, poc_type, lsb_bits, zero_delta, non_ref, cycle, refs, gaps, mbs, direct8, part, lists: own, look, keep, delay: (delay as usize).min(keep) };
    Some((id, s))
}

#[derive(Clone)]
struct Pps {
    sps: u32,
    cabac: bool,
    order: bool,
    active: [u32; 2],
    weighted: bool,
    bipred: u32,
    qp: i32,
    qs: i32,
    chroma: [i32; 2],
    deblock: bool,
    constrained: bool,
    redundant: bool,
    big: bool,
    lists: Option<Vec<List>>,
}

fn pps(nal: &[u8]) -> Option<(u32, Pps)> {
    let mut b = Bits::new(nal, 1);
    let (id, sps) = (b.ue(), b.ue());
    let (cabac, order) = (b.bit(), b.bit());
    if b.ue() != 0 {
        return None;
    }
    let active = [b.ue(), b.ue()];
    let (weighted, bipred) = (b.bit(), b.u(2));
    let (qp, qs, c) = (b.se(), b.se(), b.se());
    let (deblock, constrained, redundant) = (b.bit(), b.bit(), b.bit());
    let mut p = Pps { sps, cabac, order, active, weighted, bipred, qp, qs, chroma: [c, c], deblock, constrained, redundant, big: false, lists: None };
    if b.over() || active.iter().any(|n| *n > 31) {
        return None;
    }
    if b.more() {
        p.big = b.bit();
        p.lists = b.bit().then(|| lists(&mut b, if p.big { 8 } else { 6 }));
        p.chroma[1] = b.se();
    }
    Some((id, p))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mark {
    Short,
    Long(u32),
}

struct Frame {
    slot: Slot,
    mark: Mark,
    num: u32,
    poc: i32,
    /// Кадра в файле нет: на его месте соседний.
    absent: bool,
}

#[derive(Default)]
pub struct H264 {
    sps: BTreeMap<u32, Sps>,
    pps: BTreeMap<u32, Pps>,
    now: Option<Sps>,
    refs: Vec<Frame>,
    /// Прошлый опорный кадр: номер, старшая и младшая часть порядка.
    last_num: u32,
    last_poc: (i32, i32),
    /// Для порядка второго и третьего вида: прошлый номер и сдвиг.
    prev: (u32, i32),
    after5: bool,
    started: bool,
    /// Показ начинается с этого кадра: более ранним не хватает опорных.
    since: i32,
}

struct Slice {
    idr: bool,
    /// Опорный ли кадр.
    kept: bool,
    pps: u32,
    num: u32,
    lsb: i32,
    bottom: i32,
    delta: i32,
    ops: Option<Vec<(u32, u32, u32)>>,
    long: bool,
}

impl H264 {
    /// Запоминает заголовки; false: часть незнакомая и поток нужно отдать Windows.
    fn learn(&mut self, n: &[u8]) -> bool {
        match n[0] & 31 {
            7 => sps(n).map(|(i, s)| self.sps.insert(i, s)).is_some(),
            8 => pps(n).map(|(i, p)| self.pps.insert(i, p)).is_some(),
            // Несколько слоёв или данные, разнесённые по частям.
            2..=4 | 20 | 21 => false,
            _ => true,
        }
    }

    fn slice(&self, n: &[u8]) -> Option<Slice> {
        let mut b = Bits::new(n, 1);
        let idr = n[0] & 31 == 5;
        let kept = n[0] >> 5 & 3 != 0;
        if b.ue() != 0 {
            return None;
        }
        let kind = b.ue() % 5;
        let id = b.ue();
        let p = self.pps.get(&id)?;
        let s = self.sps.get(&p.sps)?;
        let num = b.u(s.fn_bits);
        if idr {
            b.ue();
        }
        let (mut lsb, mut bottom, mut delta) = (0, 0, 0);
        if s.poc_type == 0 {
            lsb = b.u(s.lsb_bits) as i32;
            if p.order {
                bottom = b.se();
            }
        } else if s.poc_type == 1 && !s.zero_delta {
            delta = b.se();
            if p.order {
                bottom = b.se();
            }
        }
        if p.redundant {
            b.ue();
        }
        // 0: P, 1: B, 2: I, 3: SP, 4: SI.
        let (pred, bi) = (kind == 0 || kind == 3, kind == 1);
        let mut active = p.active;
        if bi {
            b.bit();
        }
        if (pred || bi) && b.bit() {
            active[0] = b.ue();
            if bi {
                active[1] = b.ue();
            }
        }
        if active.iter().any(|n| *n > 31) {
            return None;
        }
        for _ in 0..pred as u32 + 2 * bi as u32 {
            if b.bit() {
                for _ in 0..66 {
                    if b.ue() == 3 {
                        break;
                    }
                    b.ue();
                }
            }
        }
        if p.weighted && pred || p.bipred == 1 && bi {
            (b.ue(), b.ue());
            for l in active.iter().take(1 + bi as usize) {
                for _ in 0..=*l {
                    if b.bit() {
                        (b.se(), b.se());
                    }
                    if b.bit() {
                        (b.se(), b.se(), b.se(), b.se());
                    }
                }
            }
        }
        let (mut ops, mut long) = (None, false);
        if kept && idr {
            b.bit();
            long = b.bit();
        } else if kept && b.bit() {
            let mut v = vec![];
            for _ in 0..66 {
                let op = b.ue();
                match op {
                    0 => break,
                    1 | 2 | 4 | 6 => v.push((op, b.ue(), 0)),
                    3 => v.push((op, b.ue(), b.ue())),
                    5 => v.push((op, 0, 0)),
                    _ => return None,
                }
            }
            ops = Some(v);
        }
        (!b.over()).then_some(Slice { idr, kept, pps: id, num, lsb, bottom, delta, ops, long })
    }

    /// Порядок показа: верхнее и нижнее поле.
    fn order(&mut self, s: &Sps, k: &Slice) -> (i32, i32) {
        let max = 1 << s.fn_bits;
        if s.poc_type == 0 {
            let (msb, lsb) = if k.idr { (0, 0) } else { self.last_poc };
            let half = 1 << (s.lsb_bits - 1);
            let msb = if k.lsb < lsb && lsb - k.lsb >= half {
                msb + half * 2
            } else if k.lsb > lsb && k.lsb - lsb > half {
                msb - half * 2
            } else {
                msb
            };
            if k.kept {
                self.last_poc = (msb, k.lsb);
            }
            return (msb + k.lsb, msb + k.lsb + k.bottom);
        }
        let (num, shift) = if self.after5 { (0, 0) } else { self.prev };
        let shift = if k.idr { 0 } else if num > k.num { shift + max } else { shift };
        self.prev = (k.num, shift);
        if s.poc_type == 2 {
            let t = if k.idr { 0 } else { 2 * (shift + k.num as i32) - !k.kept as i32 };
            return (t, t);
        }
        let n = s.cycle.len() as i32;
        let mut abs = if n > 0 { shift + k.num as i32 } else { 0 };
        if !k.kept && abs > 0 {
            abs -= 1;
        }
        let mut t = 0;
        if abs > 0 {
            let (c, i) = ((abs - 1) / n, (abs - 1) % n);
            t = c.wrapping_mul(s.cycle.iter().sum()) + s.cycle[..=i as usize].iter().sum::<i32>();
        }
        if !k.kept {
            t += s.non_ref;
        }
        (t + k.delta, t + k.delta + k.bottom)
    }

    /// Новый опорный кадр вытесняет самый старый.
    fn slide(&mut self, s: &Sps, num: u32) {
        let max = 1i32 << s.fn_bits;
        while self.refs.len() >= s.refs.max(1) as usize {
            let old = |f: &Frame| if f.num > num { f.num as i32 - max } else { f.num as i32 };
            let i = (0..self.refs.len()).filter(|i| self.refs[*i].mark == Mark::Short).min_by_key(|i| old(&self.refs[*i]));
            self.refs.remove(i.unwrap_or(0));
        }
    }
}

impl Codec for H264 {
    fn head(&mut self, nals: &[&[u8]]) -> Option<()> {
        nals.iter().all(|n| self.learn(n)).then_some(())
    }

    fn flush(&mut self) {
        self.refs.clear();
        (self.started, self.since) = (false, i32::MIN);
    }

    fn plan(&mut self, nals: &[&[u8]], clean: bool) -> Option<Plan> {
        let mut first: Option<Slice> = None;
        let (mut parts, mut intra) = (vec![], true);
        for (i, n) in nals.iter().enumerate() {
            let kind = n[0] & 31;
            if kind != 1 && kind != 5 {
                if !self.learn(n) {
                    return None;
                }
                continue;
            }
            let mut b = Bits::new(&n[..n.len().min(32)], 1);
            let at = b.ue();
            intra &= matches!(b.ue() % 5, 2 | 4);
            if at == 0 {
                // Второй кадр в том же куске обычным фильмам незнаком.
                if first.replace(self.slice(n)?).is_some() {
                    return None;
                }
            }
            parts.push(i);
        }
        let mut plan = Plan { parts, ..Plan::default() };
        let Some(k) = first else {
            // Начало кадра потеряно или в куске только заголовки.
            plan.parts.clear();
            return Some(plan);
        };
        let p = self.pps[&k.pps].clone();
        let s = self.sps.get(&p.sps)?.clone();
        if !self.started && !(k.idr || clean || intra) {
            plan.parts.clear();
            return Some(plan);
        }
        plan.fresh = k.idr || self.now.as_ref() != Some(&s);
        if plan.fresh {
            self.refs.clear();
        }
        self.now = Some(s.clone());
        let begin = !std::mem::replace(&mut self.started, true);
        if begin {
            (self.last_num, self.last_poc, self.prev, self.after5) = (k.num, (0, k.lsb), (k.num, 0), false);
        }
        let max = 1u32 << s.fn_bits;
        if k.idr {
            self.last_num = 0;
        } else if k.num != self.last_num && k.num != (self.last_num + 1) % max {
            // Пропавшие кадры: их место занимает последний целый.
            let miss = (k.num + max - self.last_num - 1) % max;
            if let Some(near) = self.refs.iter().max_by_key(|f| f.poc).map(|f| (f.slot.clone(), f.poc))
                && (s.gaps || miss < max / 2)
            {
                for i in (1..=miss.min(s.refs)).rev() {
                    let num = (k.num + max - i) % max;
                    self.slide(&s, num);
                    self.refs.push(Frame { slot: near.0.clone(), mark: Mark::Short, num, poc: near.1, absent: true });
                }
            }
        }
        let (top, bottom) = self.order(&s, &k);
        self.after5 = false;
        let poc = top.min(bottom);
        if begin {
            self.since = if k.idr { i32::MIN } else { poc };
        } else if k.idr {
            self.since = i32::MIN;
        }

        let mut w: Vec<u8> = Vec::with_capacity(1040);
        raw(&mut w, &[(s.mbs.0 - 1) as u16, (s.mbs.1 - 1) as u16]);
        plan.current = w.len();
        w.extend([0, s.refs as u8]);
        let flags = 1 << 4 | (k.kept as u16) << 6 | (p.constrained as u16) << 7 | (p.weighted as u16) << 8 | (p.bipred as u16) << 9 | 1 << 11 | 1 << 12 | (p.big as u16) << 13 | ((s.level >= 31) as u16) << 14 | (intra as u16) << 15;
        raw(&mut w, &[flags]);
        w.extend([0, 0]);
        raw(&mut w, &[3u16]);
        plan.number = w.len();
        raw(&mut w, &[0u32]);
        let refs: Vec<&Frame> = self.refs.iter().take(16).collect();
        let all = |f: &dyn Fn(&Frame, &mut Vec<u8>), none: &[u8], w: &mut Vec<u8>| {
            for i in 0..16 {
                match refs.get(i) {
                    Some(r) => f(r, w),
                    None => w.extend(none),
                }
            }
        };
        all(&|r, w| w.push(r.slot.layer() as u8 | (matches!(r.mark, Mark::Long(_)) as u8) << 7), &[255], &mut w);
        raw(&mut w, &[top, bottom]);
        all(&|r, w| raw(w, &[r.poc, r.poc]), &[0; 8], &mut w);
        w.extend([p.qs as i8 as u8, p.chroma[0] as i8 as u8, p.chroma[1] as i8 as u8, 1, p.qp as i8 as u8, p.active[0] as u8, p.active[1] as u8, 0]);
        all(&|r, w| raw(w, &[if let Mark::Long(i) = r.mark { i as u16 } else { r.num as u16 }]), &[0; 2], &mut w);
        raw(&mut w, &[(0..refs.len()).fold(0u32, |v, i| v | 3 << (2 * i))]);
        raw(&mut w, &[refs.iter().enumerate().fold(0u16, |v, (i, r)| v | (r.absent as u16) << i), k.num as u16]);
        w.extend([(s.fn_bits - 4) as u8, s.poc_type as u8, if s.poc_type == 0 { s.lsb_bits as u8 - 4 } else { 0 }, s.zero_delta as u8, s.direct8 as u8, p.cabac as u8, p.order as u8, 0, 0, p.deblock as u8, p.redundant as u8, 0]);
        w.resize(1040, 0);
        plan.params = w;
        let base = s.lists.as_ref().map(|l| matrix(l, &USUAL));
        let m = match &p.lists {
            Some(l) => matrix(l, base.as_ref().unwrap_or(&USUAL)),
            None => base.unwrap_or(FLAT),
        };
        plan.matrix = m.small.iter().flatten().chain(m.big.iter().flatten()).copied().collect();
        plan.uses = refs.iter().map(|r| r.slot.clone()).collect();
        plan.poc = poc;
        plan.show = poc >= self.since;
        plan.delay = s.delay;
        plan.keep = s.keep;
        plan.size = (s.mbs.0 * 16, s.mbs.1 * 16);
        plan.part = s.part;
        plan.look = s.look;

        // Что станет с опорными кадрами после этого.
        plan.stays = k.kept;
        if !k.kept {
            return Some(plan);
        }
        let mut mark = Mark::Short;
        let (mut num, mut at) = (k.num, poc);
        self.last_num = k.num;
        if k.idr {
            self.refs.clear();
            if k.long {
                mark = Mark::Long(0);
            }
        } else if let Some(ops) = &k.ops {
            let near = |f: &Frame, d: u32| f.mark == Mark::Short && f.num == (k.num + max - d.wrapping_add(1) % max) % max;
            for (op, a, c) in ops.iter().copied() {
                match op {
                    1 => self.refs.retain(|f| !near(f, a)),
                    2 => self.refs.retain(|f| f.mark != Mark::Long(a)),
                    3 => {
                        self.refs.retain(|f| f.mark != Mark::Long(c));
                        if let Some(f) = self.refs.iter_mut().find(|f| near(f, a)) {
                            f.mark = Mark::Long(c);
                        }
                    }
                    4 => self.refs.retain(|f| !matches!(f.mark, Mark::Long(i) if i >= a)),
                    5 => {
                        self.refs.clear();
                        (num, at, plan.reset) = (0, 0, true);
                        self.last_num = 0;
                        self.last_poc = (0, top - poc);
                        self.prev = (0, 0);
                        self.after5 = true;
                        self.since = i32::MIN;
                    }
                    _ => {
                        self.refs.retain(|f| f.mark != Mark::Long(a));
                        mark = Mark::Long(a);
                    }
                }
            }
        }
        if mark == Mark::Short {
            self.slide(&s, num);
        }
        plan.poc = at;
        self.refs.truncate(15);
        self.refs.push(Frame { slot: Slot::default(), mark, num, poc: at, absent: false });
        Some(plan)
    }

    fn placed(&mut self, slot: &Slot) {
        if let Some(f) = self.refs.last_mut() {
            f.slot = slot.clone();
        }
    }
}
