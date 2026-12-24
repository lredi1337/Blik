//! Звук из файла через системные декодеры: стерео с нужного места,
//! со сдвигом и с другой скоростью без изменения высоты.

use std::io::Read;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::*;

/// Обычная частота; музыке при монопольном выводе достаётся своя.
pub const RATE: u32 = 48000;

/// Просит отдавать дорожку в стерео с частотой hz: пересчёт и сведение делает Windows.
pub fn set(r: &IMFSourceReader, n: u32, hz: u32) -> Result<()> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, hz)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 8)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, hz * 8)?;
        r.SetCurrentMediaType(n, None, &t)
    }
}

/// Просит все каналы, если их больше двух: сводим сами, так речь не теряется.
fn wide(r: &IMFSourceReader, n: u32, hz: u32) -> Option<(usize, u32)> {
    unsafe {
        let ch = r.GetNativeMediaType(n, 0).ok()?.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).ok()?;
        if !(3..=8).contains(&ch) {
            return None;
        }
        let t = MFCreateMediaType().ok()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).ok()?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).ok()?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, ch).ok()?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, hz).ok()?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32).ok()?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, ch * 4).ok()?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, hz * ch * 4).ok()?;
        r.SetCurrentMediaType(n, None, &t).ok()?;
        let now = r.GetCurrentMediaType(n).ok()?;
        let got = |k| now.GetUINT32(k).ok();
        if got(&MF_MT_AUDIO_NUM_CHANNELS)? != ch || got(&MF_MT_AUDIO_SAMPLES_PER_SECOND)? != hz {
            return None;
        }
        // Маски нет: обычный порядок для такого числа каналов.
        let usual = [0x7, 0x33, 0x37, 0x3f, 0x13f, 0x63f][ch as usize - 3];
        Some((ch as usize, got(&MF_MT_AUDIO_CHANNEL_MASK).filter(|m| m.count_ones() == ch).unwrap_or(usual)))
    }
}

/// Частота, с которой звук записан.
pub fn native(r: &IMFSourceReader, n: u32) -> Option<u32> {
    unsafe { r.GetNativeMediaType(n, 0).ok()?.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).ok() }
}

pub struct Pcm {
    r: IMFSourceReader,
    n: u32,
    hz: f64,
    /// Сколько каналов отдаёт декодер и какие они; None: уже стерео.
    wide: Option<(usize, u32)>,
    /// Время в файле, с которого продолжается звук.
    at: f64,
    end: bool,
    /// Сколько чисел в конце файла лишние: придерживаем их, пока файл не кончился.
    tail: usize,
    /// Первый кусок после перемотки ещё не пришёл: его время проверяем точно.
    fresh: bool,
    /// Тишина перед началом, в кадрах.
    quiet: usize,
    raw: Vec<f32>,
    used: usize,
    pace: Option<Pace>,
    out: Vec<u8>,
    sent: usize,
}

impl Pcm {
    /// delay: на сколько секунд звук позже картинки.
    /// used: из r уже читали.
    /// hz: частота на выходе, edges: сколько секунд отрезать в начале и в конце файла.
    pub fn open(r: &IMFSourceReader, used: bool, n: u32, at: f64, rate: f64, delay: f64, hz: u32, edges: (f64, f64)) -> Result<Pcm> {
        unsafe {
            r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            r.SetStreamSelection(n, true)?;
        }
        let wide = wide(r, n, hz);
        if wide.is_none() {
            set(r, n, hz)?;
        }
        let from = at - delay;
        // Обрезанный MKV перематывать нельзя: в начало лишний раз не прыгаем.
        if from > 0.0 || used {
            crate::own::jump(r, if from > 0.0 { from + edges.0 } else { 0.0 })?;
        }
        let hz = hz as f64;
        // Смена скорости смотрит вперёд на FIND: столько и добавляем в начало.
        let quiet = ((-from).max(0.0) * hz) as usize + if rate != 1.0 { FIND } else { 0 };
        Ok(Pcm { r: r.clone(), n, hz, wide, at: from.max(0.0) + edges.0, end: false, tail: (edges.1 * hz).round() as usize * 2, fresh: true, quiet, raw: vec![], used: 0, pace: (rate != 1.0).then(|| Pace::new(rate)), out: vec![], sent: 0 })
    }

    /// Дочитывает ещё кусок в raw.
    fn more(&mut self) -> Result<()> {
        if self.quiet > 0 {
            let n = self.quiet.min(4800);
            self.quiet -= n;
            self.raw.resize(self.raw.len() + n * 2, 0.0);
            return Ok(());
        }
        unsafe {
            let (mut f, mut ts, mut s) = (0, 0, None);
            self.r.ReadSample(self.n, 0, None, Some(&mut f), Some(&mut ts), Some(&mut s))?;
            self.end = f & (MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0) as u32 != 0;
            let Some(s) = s else { return Ok(()) };
            let b = s.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut n))?;
            let v = std::slice::from_raw_parts(p as *const f32, n as usize / 4);
            let mixed: Vec<f32>;
            let v = match self.wide {
                Some((ch, mask)) => {
                    let k = crate::fx::mix();
                    mixed = v.chunks_exact(ch).flat_map(|f| crate::fx::down(f, mask, k)).collect();
                    &mixed[..]
                }
                None => v,
            };
            // Время в файле ушло от нашего счёта: лишнее отрезаем, дыру заполняем тишиной.
            let gap = ts as f64 / 1e7 - self.at;
            let (mut cut, mut hole) = (0, 0);
            if gap < if self.fresh { -0.0005 } else { -0.06 } {
                cut = ((-gap * self.hz).round() as usize * 2).min(v.len());
            } else if gap > if self.fresh { 0.0005 } else { 0.06 } {
                hole = (gap.min(10.0) * self.hz).round() as usize * 2;
            }
            self.raw.resize(self.raw.len() + hole, 0.0);
            self.raw.extend_from_slice(&v[cut..]);
            self.fresh &= cut == v.len();
            self.at += (hole + v.len() - cut) as f64 / 2.0 / self.hz;
            b.Unlock()
        }
    }

    fn fill(&mut self) -> Result<()> {
        self.out.clear();
        self.sent = 0;
        while self.out.is_empty() && !(self.end && self.raw.len() - self.used < 2) {
            let need = self.pace.as_ref().map_or(2, Pace::need) + self.tail;
            while self.raw.len() - self.used < need && !self.end {
                self.more()?;
                if self.end {
                    let n = self.raw.len().saturating_sub(self.tail).max(self.used);
                    self.raw.truncate(n);
                    self.tail = 0;
                    if self.raw.len() - self.used < 2 {
                        return Ok(());
                    }
                }
            }
            let ready = self.raw.len() - self.tail;
            match &mut self.pace {
                Some(p) => {
                    let (v, n) = p.run(&self.raw[self.used..ready]);
                    self.out.extend(v.iter().flat_map(|x| x.to_le_bytes()));
                    self.used += n;
                }
                None => {
                    self.out.extend(self.raw[self.used..ready].iter().flat_map(|x| x.to_le_bytes()));
                    self.used = ready;
                }
            }
            if self.used > 9600 || self.used == self.raw.len() {
                self.raw.drain(..self.used);
                self.used = 0;
            }
        }
        Ok(())
    }
}

impl Read for Pcm {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if self.sent == self.out.len() {
            self.fill().map_err(|_| std::io::ErrorKind::Other)?;
        }
        let n = b.len().min(self.out.len() - self.sent);
        b[..n].copy_from_slice(&self.out[self.sent..self.sent + n]);
        self.sent += n;
        Ok(n)
    }
}

/// Меняет скорость, не меняя высоты: складывает внахлёст похожие куски (WSOLA).
struct Pace {
    rate: f64,
    /// Чем должен продолжаться уже отданный звук: кусок длиной LAP.
    tail: Vec<f32>,
    /// Дробная часть места в исходном звуке.
    part: f64,
}

/// Перекрытие и шаг, в кадрах: 10 мс.
const LAP: usize = 480;
/// Как далеко ищем похожее место: 12 мс в обе стороны.
const FIND: usize = 576;

impl Pace {
    fn new(rate: f64) -> Pace {
        Pace { rate, tail: vec![], part: 0.0 }
    }
    /// Сколько чисел нужно на один шаг.
    fn need(&self) -> usize {
        ((LAP as f64 * self.rate) as usize + 2 * FIND + 2 * LAP + 2) * 2
    }
    /// Готовый звук и сколько исходного потрачено.
    fn run(&mut self, v: &[f32]) -> (Vec<f32>, usize) {
        if v.len() < self.need() {
            // Хвост файла короче шага: отдаём как есть.
            return (v.to_vec(), v.len());
        }
        let mono = |i: usize| v[i * 2] + v[i * 2 + 1];
        let mut best = (f32::MIN, FIND);
        if self.tail.is_empty() {
            self.tail = v[FIND * 2..(FIND + LAP) * 2].to_vec();
        } else {
            let t: Vec<f32> = (0..LAP).map(|i| self.tail[i * 2] + self.tail[i * 2 + 1]).collect();
            let like = |at: usize, by: usize| {
                let (mut a, mut e) = (0.0, 1e-9);
                for i in (0..LAP).step_by(by) {
                    let x = mono(at + i);
                    a += x * t[i];
                    e += x * x;
                }
                a / f32::sqrt(e)
            };
            // Сначала грубо, потом точно рядом с лучшим.
            for at in (0..=2 * FIND).step_by(6) {
                let k = like(at, 4);
                if k > best.0 {
                    best = (k, at);
                }
            }
            let mid = best.1;
            best.0 = f32::MIN;
            for at in mid.saturating_sub(6)..=(mid + 6).min(2 * FIND) {
                let k = like(at, 1);
                if k > best.0 {
                    best = (k, at);
                }
            }
        }
        let at = best.1 * 2;
        let out = (0..LAP * 2)
            .map(|i| {
                let k = 0.5 - 0.5 * (std::f32::consts::PI * ((i / 2) as f32 + 0.5) / LAP as f32).cos();
                self.tail[i] * (1.0 - k) + v[at + i] * k
            })
            .collect();
        self.tail = v[at + LAP * 2..at + LAP * 4].to_vec();
        self.part += LAP as f64 * self.rate;
        let n = self.part as usize;
        self.part -= n as f64;
        (out, n * 2)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Уровни тонов каждого канала в готовом стерео. BLIK_SOUND: файлы через «;», где у каналов тоны 300, 500, 700, 60, 1100, 1300, 1700, 1900 Гц.
    #[test]
    #[ignore]
    fn mixes_files() {
        let list = std::env::var("BLIK_SOUND").unwrap();
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        for f in list.split(';') {
            let r = match crate::own::reader(std::path::Path::new(f), None, false) {
                Ok(r) => r,
                Err(e) => {
                    println!("{f}: {e}");
                    continue;
                }
            };
            let mut p = match Pcm::open(&r, false, 0, 1.0, 1.0, 0.0, RATE, (0.0, 0.0)) {
                Ok(p) => p,
                Err(e) => {
                    println!("{f}: {e}");
                    continue;
                }
            };
            let mut b = vec![0u8; 96000 * 8];
            p.read_exact(&mut b).unwrap();
            let v: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect();
            print!("{} {:?}", f.rsplit('/').next().unwrap(), p.wide);
            for hz in [300, 500, 700, 60, 1100, 1300, 1700, 1900] {
                let amp = |k: usize| {
                    let (mut a, mut c) = (0.0, 0.0);
                    for (i, x) in v.chunks_exact(2).enumerate() {
                        let w = (i % 48000) as f64 * hz as f64 * std::f64::consts::TAU / 48000.0;
                        (a, c) = (a + x[k] as f64 * w.sin(), c + x[k] as f64 * w.cos());
                    }
                    f64::hypot(a, c) / 48000.0 / 0.2
                };
                print!("  {hz}:{:.2}/{:.2}", amp(0), amp(1));
            }
            println!();
        }
    }

    /// Декодирует файлы из BLIK_SOUND целиком и кладёт рядом сырой звук «имя.f32».
    #[test]
    #[ignore]
    fn dumps_files() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        for f in std::env::var("BLIK_SOUND").unwrap().split(';') {
            let r = crate::own::reader(std::path::Path::new(f), None, false).unwrap();
            let edges = if std::env::var_os("BLIK_WHOLE").is_some() { (0.0, 0.0) } else { crate::gapless::edges(std::path::Path::new(f)) };
            let (mut v, mut p) = (vec![], Pcm::open(&r, false, 0, 0.0, 1.0, 0.0, RATE, edges).unwrap());
            p.read_to_end(&mut v).unwrap();
            println!("{f}: {} кадров", v.len() / 8);
            std::fs::write(format!("{f}.f32"), v).unwrap();
        }
    }

    #[test]
    fn keeps_pitch() {
        let v: Vec<f32> = (0..48000 * 4).map(|i| ((i / 2) as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.5).collect();
        for rate in [0.5, 0.75, 1.25, 2.0] {
            let (mut p, mut at, mut out) = (Pace::new(rate), 0, vec![]);
            while v.len() - at >= p.need() {
                let (x, n) = p.run(&v[at..]);
                out.extend(x);
                at += n;
            }
            let long = out.len() as f64 / at as f64 * rate;
            assert!((long - 1.0).abs() < 0.01, "{rate}: длина {long}");
            // Период тот же, что у 440 Гц, и громкость не гуляет.
            let ups = out.chunks_exact(2).map(|c| c[0]).collect::<Vec<_>>().windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
            let hz = ups as f64 / (out.len() as f64 / 2.0 / 48000.0);
            assert!((hz - 440.0).abs() < 3.0, "{rate}: {hz} Гц");
            for w in out.chunks_exact(960).skip(2) {
                let m = w.iter().fold(0.0f32, |a, b| a.max(b.abs()));
                assert!((0.45..0.52).contains(&m), "{rate}: {m}");
            }
        }
    }
}
