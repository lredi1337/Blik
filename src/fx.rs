//! Обработка звука: эквалайзер, ровная громкость, ночной режим, разборчивая речь, каналы.
//! Одна на все движки. Пока всё выключено, звук проходит нетронутым.

use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Середины полос эквалайзера, Гц.
pub const BANDS: [f32; 10] = [31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Ways {
    #[default]
    Stereo,
    /// Один канал в оба уха.
    Left,
    Right,
    Mono,
    Swap,
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Set {
    /// Усиление полос, дБ.
    pub eq: [f32; BANDS.len()],
    pub even: bool,
    /// Поправка громкости из самого файла (ReplayGain), дБ.
    pub gain: Option<f32>,
    pub night: bool,
    /// Разборчивость речи: 0, 1, 2.
    pub voice: u8,
    pub ways: Ways,
}

static NOW: Mutex<Set> = Mutex::new(Set { eq: [0.0; BANDS.len()], even: false, gain: None, night: false, voice: 0, ways: Ways::Stereo });
static TURN: AtomicU32 = AtomicU32::new(1);
/// К какой громкости уже привыкли в этом файле: после перемотки начинаем с неё. 0: ещё ни к какой.
static LAST: AtomicU32 = AtomicU32::new(0);

/// Начался другой файл.
pub fn fresh() {
    LAST.store(0, Relaxed);
}

pub fn now() -> Set {
    *NOW.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn put(s: Set) {
    let mut g = NOW.lock().unwrap_or_else(|e| e.into_inner());
    if *g != s {
        *g = s;
        TURN.fetch_add(1, Relaxed);
    }
}

/// Громкость центрального канала, в нём обычно речь, и задних при сведении в стерео.
pub fn mix() -> (f32, f32) {
    let c = std::f32::consts::FRAC_1_SQRT_2;
    match now().voice {
        0 => (c, c),
        1 => (c * 1.3, c * 0.8),
        _ => (c * 1.6, c * 0.6),
    }
}

/// Сводит кадр из n каналов в стерео. mask: какие это каналы, как в Windows.
pub fn down(v: &[f32], mask: u32, (center, side): (f32, f32)) -> [f32; 2] {
    let (mut l, mut r) = (0.0, 0.0);
    let mut bit = 0;
    for x in v {
        // Каналы идут в порядке битов маски.
        while bit < 32 && mask >> bit & 1 == 0 {
            bit += 1;
        }
        match bit {
            0 => l += x,
            1 => r += x,
            2 => (l, r) = (l + x * center, r + x * center),
            // Низкие частоты при сведении отбрасывают: иначе хрипит.
            3 => {}
            4 | 9 => l += x * side,
            5 | 10 => r += x * side,
            6 => l += x * 0.9239,
            7 => r += x * 0.9239,
            8 => (l, r) = (l + x * side * 0.7071, r + x * side * 0.7071),
            _ => {}
        }
        bit += 1;
    }
    [l, r]
}

#[derive(Clone, Copy, Default)]
struct Filter {
    k: [f32; 5],
    z: [f32; 2],
}

impl Filter {
    /// Подъём вокруг частоты f шириной 1/q, дБ.
    fn peak(f: f32, q: f32, db: f32, rate: f32) -> Filter {
        let f = f.min(rate * 0.45);
        let (a, w) = (10f32.powf(db / 40.0), std::f32::consts::TAU * f / rate);
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let n = 1.0 + al / a;
        Filter { k: [(1.0 + al * a) / n, -2.0 * c / n, (1.0 - al * a) / n, -2.0 * c / n, (1.0 - al / a) / n], z: [0.0; 2] }
    }
    fn run(&mut self, x: f32) -> f32 {
        let [b0, b1, b2, a1, a2] = self.k;
        let y = b0 * x + self.z[0];
        self.z[0] = b1 * x - a1 * y + self.z[1];
        self.z[1] = b2 * x - a2 * y;
        y
    }
}

/// Через сколько кадров пересчитываем громкость.
const STEP: usize = 64;

#[derive(Default)]
pub struct Fx {
    turn: u32,
    set: Set,
    form: (usize, u32),
    eq: Vec<[Filter; BANDS.len()]>,
    speech: Filter,
    /// Средняя мощность: быстрая для ночного режима, медленная для ровной громкости.
    fast: f32,
    slow: f32,
    heard: f32,
    level: f32,
    gain: f32,
}

fn db(v: f32) -> f32 {
    10f32.powf(v / 20.0)
}

impl Fx {
    /// Есть ли что делать; false: звук трогать не надо.
    pub fn ready(&mut self, ch: usize, rate: u32) -> bool {
        let turn = TURN.load(Relaxed);
        if turn != self.turn || self.form != (ch, rate) {
            self.turn = turn;
            self.adopt(now(), ch, rate);
        }
        let s = &self.set;
        // Выключили: последний кусок ещё плавно возвращаем к обычной громкости.
        s.even || s.night || s.voice > 0 || s.ways != Ways::Stereo || !self.eq.is_empty() || self.gain != 1.0
    }

    fn adopt(&mut self, set: Set, ch: usize, rate: u32) {
        let old = std::mem::take(&mut self.eq);
        (self.set, self.form) = (set, (ch, rate));
        if self.set.eq != [0.0; BANDS.len()] {
            self.eq = vec![std::array::from_fn(|i| Filter::peak(BANDS[i], 1.2, self.set.eq[i], rate as f32)); ch];
            // Память фильтров оставляем: иначе щёлкнет.
            for (n, o) in self.eq.iter_mut().zip(old) {
                n.iter_mut().zip(o).for_each(|(n, o)| n.z = o.z);
            }
        }
        let z = self.speech.z;
        self.speech = Filter { z, ..Filter::peak(2000.0, 0.5, [0.0, 5.0, 8.0][self.set.voice.min(2) as usize], rate as f32) };
        if self.gain == 0.0 {
            (self.gain, self.level) = (1.0, 1.0);
            let last = f32::from_bits(LAST.load(Relaxed));
            if last > 0.0 {
                (self.level, self.gain, self.heard, self.slow) = (last, last, 4.0, (0.1 / last).powi(2));
            }
        }
    }

    /// Обрабатывает кадры на месте.
    pub fn run(&mut self, v: &mut [f32]) {
        let (ch, rate) = (self.form.0, self.form.1 as f32);
        for part in v.chunks_mut(STEP * ch) {
            if ch == 2 {
                self.ways(part);
            }
            if !self.eq.is_empty() {
                for f in part.chunks_exact_mut(ch) {
                    for (x, e) in f.iter_mut().zip(&mut self.eq) {
                        *x = e.iter_mut().fold(*x, |x, e| e.run(x));
                    }
                }
            }
            let to = self.loudness(part, rate);
            // Меняем плавно, чтобы не трещало.
            let (from, n) = (self.gain, part.len() / ch);
            for (i, f) in part.chunks_exact_mut(ch).enumerate() {
                let k = from + (to - from) * (i + 1) as f32 / n as f32;
                f.iter_mut().for_each(|x| *x *= k);
            }
            self.gain = to;
        }
    }

    fn ways(&mut self, v: &mut [f32]) {
        let (voice, ways) = (self.set.voice, self.set.ways);
        let side = [1.0, 0.8, 0.6][voice.min(2) as usize];
        for f in v.chunks_exact_mut(2) {
            let [l, r] = [f[0], f[1]];
            let [l, r] = match ways {
                Ways::Stereo => [l, r],
                Ways::Left => [l; 2],
                Ways::Right => [r; 2],
                Ways::Mono => [(l + r) / 2.0; 2],
                Ways::Swap => [r, l],
            };
            // Речь обычно посередине: её частоты поднимаем, а края убавляем.
            let [l, r] = if voice > 0 {
                let (m, s) = (self.speech.run((l + r) / 2.0), (l - r) / 2.0 * side);
                [m + s, m - s]
            } else {
                [l, r]
            };
            (f[0], f[1]) = (l, r);
        }
    }

    /// Во сколько раз усилить этот кусок.
    fn loudness(&mut self, v: &[f32], rate: f32) -> f32 {
        let mut g = 1.0;
        let power = v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32;
        let dt = (v.len() / self.form.0) as f32 / rate;
        if self.set.even {
            if let Some(d) = self.set.gain {
                g = db(d);
            } else {
                // Паузы не считаем: иначе после тишины грохнет.
                if power > 1e-5 {
                    self.heard += dt;
                    let k = dt / self.heard.clamp(0.3, 4.0);
                    self.slow += (power - self.slow) * k.min(1.0);
                }
                if self.heard > 0.2 {
                    // Цель: средняя громкость около −20 дБ.
                    let want = (0.1 / self.slow.sqrt().max(1e-4)).clamp(0.25, 4.0);
                    let speed = if want < self.level { 0.5 } else { 0.18 } * if self.heard < 1.5 { 6.0 } else { 1.0 };
                    self.level *= (want / self.level).ln().clamp(-speed * dt, speed * dt).exp();
                    LAST.store(self.level.to_bits(), Relaxed);
                }
                g = self.level;
            }
        }
        if self.set.night {
            let p = power * g * g;
            let k = dt / if p > self.fast { 0.01 } else { 0.25 };
            self.fast += (p - self.fast) * k.min(1.0);
            // Громче −35 дБ прижимаем вчетверо, зато всё целиком поднимаем.
            let over = (10.0 * self.fast.max(1e-9).log10() + 35.0).max(0.0);
            g *= db(11.0 - over * 0.75);
        }
        g
    }
}

/// Поправка громкости, записанная в музыкальном файле: ReplayGain или R128.
pub fn replay_gain(p: &Path) -> Option<f32> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(p).ok()?;
    let mut b = vec![];
    // Метки лежат в начале, а у APE в конце файла.
    f.by_ref().take(512 << 10).read_to_end(&mut b).ok()?;
    if let Some(g) = find_gain(&b) {
        return Some(g);
    }
    b.clear();
    let n = f.seek(SeekFrom::End(0)).ok()?;
    f.seek(SeekFrom::Start(n.saturating_sub(64 << 10))).ok()?;
    f.read_to_end(&mut b).ok()?;
    find_gain(&b)
}

fn find_gain(b: &[u8]) -> Option<f32> {
    let find = |name: &[u8]| -> Option<String> {
        let i = b.windows(name.len()).position(|w| w.eq_ignore_ascii_case(name))? + name.len();
        // Между именем и числом бывают нули, знак равенства и пометка UTF-16.
        let v: Vec<u8> = b[i..].iter().take(60).copied().filter(|c| !matches!(c, 0 | 0xff | 0xfe)).collect();
        let s = v.iter().skip_while(|c| !matches!(c, b'-' | b'+' | b'0'..=b'9')).take_while(|c| matches!(c, b'-' | b'+' | b'.' | b'0'..=b'9'));
        Some(s.map(|c| *c as char).collect())
    };
    let wide: Vec<u8> = b"replaygain_track_gain".iter().flat_map(|c| [*c, 0]).collect();
    let wide = &wide[..wide.len() - 1];
    let g = find(b"replaygain_track_gain").or_else(|| find(wide)).and_then(|s| s.parse::<f32>().ok());
    // R128: в 1/256 дБ и на 5 дБ тише.
    let g = g.or_else(|| find(b"R128_TRACK_GAIN=").and_then(|s| s.parse::<f32>().ok()).map(|v| v / 256.0 + 5.0));
    g.filter(|v| v.is_finite()).map(|v| v.clamp(-24.0, 12.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(set: Set, v: &mut [f32]) {
        // Настройки общие для всей программы, поэтому ставим их прямо в обработчик.
        fresh();
        let mut f = Fx::default();
        f.adopt(set, 2, 48000);
        f.run(v);
    }
    fn tone(hz: f32, amp: f32, sec: f32) -> Vec<f32> {
        (0..(48000.0 * sec) as usize).flat_map(|i| [(i as f32 * hz * std::f32::consts::TAU / 48000.0).sin() * amp; 2]).collect()
    }
    fn level(v: &[f32]) -> f32 {
        20.0 * (v.iter().map(|x| x * x).sum::<f32>() / v.len() as f32).sqrt().log10()
    }

    #[test]
    fn shapes_sound() {
        let mut v = tone(1000.0, 0.1, 0.1);
        let old = v.clone();
        run(Set::default(), &mut v);
        assert!(v == old && !Fx::default().ready(2, 48000));
        // Полоса поднимает свою частоту, далёкую не трогает.
        for (hz, want) in [(62.5, 9.0), (4000.0, 0.0)] {
            let mut v = tone(hz, 0.1, 1.0);
            let was = level(&v);
            run(Set { eq: std::array::from_fn(|i| if i == 1 { 9.0 } else { 0.0 }), ..Set::default() }, &mut v);
            assert!((level(&v[48000..]) - was - want).abs() < 0.5, "{hz}: {}", level(&v[48000..]) - was);
        }
        // Тихое и громкое сближаются.
        let far = |set: Set| {
            let l = [0.01, 0.5].map(|a| {
                let mut v = tone(500.0, a, 12.0);
                run(set, &mut v);
                let n = v.len();
                level(&v[n - 48000..])
            });
            l[1] - l[0]
        };
        let (night, even) = (far(Set { night: true, ..Set::default() }), far(Set { even: true, ..Set::default() }));
        assert!((5.0..15.0).contains(&night), "{night}");
        assert!((5.0..16.0).contains(&even), "{even}");
        let mut v = tone(500.0, 0.1, 0.5);
        run(Set { even: true, gain: Some(-6.0), ..Set::default() }, &mut v);
        assert!((level(&v[24000..]) + 23.0 + 6.0).abs() < 0.2);
        let mut v = vec![0.2, 0.4];
        run(Set { ways: Ways::Swap, ..Set::default() }, &mut v);
        assert_eq!(v, [0.4, 0.2]);
    }

    #[test]
    fn mixes_channels() {
        let k = (0.7, 0.5);
        // Обычный порядок 5.1: левый, правый, центр, низкие, задние.
        assert_eq!(down(&[1.0, 0.0, 0.0, 0.0, 0.0, 0.0], 0x3f, k), [1.0, 0.0]);
        assert_eq!(down(&[0.0, 0.0, 1.0, 0.0, 0.0, 0.0], 0x3f, k), [0.7, 0.7]);
        assert_eq!(down(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0], 0x3f, k), [0.0, 0.0]);
        assert_eq!(down(&[0.0, 0.0, 0.0, 0.0, 0.0, 1.0], 0x60f, k), [0.0, 0.5]);
        assert_eq!(down(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 0.0], 0x63f, k), [1.0, 0.0]);
    }

    #[test]
    fn reads_gain() {
        assert_eq!(find_gain(b"....TXXX\0\0REPLAYGAIN_TRACK_GAIN\0-7.32 dB\0"), Some(-7.32));
        assert_eq!(find_gain(b"replaygain_track_gain=+2.10 dB"), Some(2.1));
        let w: Vec<u8> = "replaygain_track_gain".encode_utf16().chain([0, 0xfeff]).chain("-3.5 dB".encode_utf16()).flat_map(u16::to_le_bytes).collect();
        assert_eq!(find_gain(&w), Some(-3.5));
        assert_eq!(find_gain(b"R128_TRACK_GAIN=-1280"), Some(0.0));
        assert_eq!((find_gain(b"replaygain_track_gain="), find_gain(b"")), (None, None));
    }
}
