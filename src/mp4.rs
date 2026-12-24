//! Чтение MP4 и MOV: где в файле лежит каждый сжатый кадр. Таблицы кадров остаются на диске
//! и читаются по мере надобности: у длинного фильма это несколько мегабайт.

use std::fs::File;
use std::io::Result;
use std::sync::Arc;
use windows::Win32::Media::MediaFoundation::*;

use crate::demux::{Cursor, Disk, Packet, Track, num_be};

/// Как в mkv.rs: разгон для декодера звука.
const RUN_UP: i64 = 1_000_000;

/// Запись файла: вид, начало и конец содержимого.
fn boxes(d: &mut Disk, mut at: u64, end: u64) -> Option<Vec<([u8; 4], u64, u64)>> {
    let mut v = vec![];
    while at + 8 <= end {
        let h = d.peek(at, 16).ok()?;
        let kind = h.get(4..8)?.try_into().ok()?;
        let (len, skip) = match num_be(&h[..4]) {
            0 => (end - at, 8),
            1 => (num_be(h.get(8..16)?), 16),
            n => (n, 8),
        };
        if len < skip || at.checked_add(len)? > end {
            // Обрезанный хвост: дальше ничего целого нет.
            break;
        }
        // В целых файлах записей десятки; тысячи бывают только в испорченных.
        if v.len() == 10_000 {
            return None;
        }
        v.push((kind, at + skip, at + len));
        at += len;
    }
    Some(v)
}

fn find(v: &[([u8; 4], u64, u64)], k: &[u8; 4]) -> Option<(u64, u64)> {
    v.iter().find(|b| b.0 == *k).map(|b| (b.1, b.2))
}

/// Таблица из одинаковых строк, лежащая в файле.
struct Table {
    d: Disk,
    at: u64,
    n: u32,
    row: u64,
}

impl Table {
    /// skip: где начинаются строки, row: длина строки.
    fn new(d: &mut Disk, place: Option<(u64, u64)>, row: u64) -> Option<Table> {
        let Some((at, end)) = place else { return Some(Table { d: d.again(16), at: 0, n: 0, row }) };
        let n = num_be(d.peek(at + 4, 4).ok()?) as u32;
        (at + 8 + n as u64 * row <= end).then(|| Table { d: d.again(4096), at: at + 8, n, row })
    }
    fn get(&mut self, i: u32, part: u64, size: usize) -> Result<u64> {
        if i >= self.n {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        Ok(num_be(self.d.peek(self.at + i as u64 * self.row + part, size)?))
    }
}

/// Таблица повторов: строка (сколько кадров, значение).
struct Runs {
    t: Table,
    i: u32,
    left: u32,
    value: u32,
}

impl Runs {
    fn new(t: Table) -> Runs {
        Runs { t, i: 0, left: 0, value: 0 }
    }
    fn rewind(&mut self) {
        (self.i, self.left, self.value) = (0, 0, 0);
    }
    /// Значение для следующего кадра; за концом таблицы остаётся последнее.
    fn next(&mut self) -> Result<u32> {
        while self.left == 0 && self.i < self.t.n {
            self.left = self.t.get(self.i, 0, 4)? as u32;
            self.value = self.t.get(self.i, 4, 4)? as u32;
            self.i += 1;
        }
        self.left = self.left.saturating_sub(1);
        Ok(self.value)
    }
}

pub fn open(f: &Arc<File>) -> Option<Vec<Track>> {
    let mut d = Disk::new(f, 4096).ok()?;
    let top = {
        let size = d.size;
        boxes(&mut d, 0, size)?
    };
    let moov = find(&top, b"moov")?;
    let moov = boxes(&mut d, moov.0, moov.1)?;
    // Файл из отдельных кусков (так пишут трансляции): его читает Windows.
    if find(&moov, b"mvex").is_some() || find(&top, b"moof").is_some() {
        return None;
    }
    let (h, _) = find(&moov, b"mvhd")?;
    let long = d.peek(h, 1).ok()?.first()? == &1;
    let scale = num_be(d.peek(h + if long { 20 } else { 12 }, 4).ok()?).max(1);
    let mut v = vec![];
    // Windows называет дорожки с конца.
    for t in moov.iter().rev().filter(|b| b.0 == *b"trak") {
        v.extend(track(&mut d, t.1, t.2, scale));
    }
    Some(v)
}

/// На сколько раньше записанного показывать дорожку, в единицах по 100 нс. movie и own: сколько
/// единиц времени в секунде у файла и у дорожки. None: монтаж сложнее простого сдвига.
fn shift(d: &mut Disk, place: Option<(u64, u64)>, movie: u64, own: u64) -> Option<i64> {
    let Some((at, end)) = place else { return Some(0) };
    let long = d.peek(at, 1).ok()?.first()? == &1;
    let (n, size) = (num_be(d.peek(at + 4, 4).ok()?), if long { 8 } else { 4 });
    let (mut wait, mut from) = (0, None);
    for i in 0..n {
        let row = d.peek(at + 8 + i * (size as u64 * 2 + 4), size * 2).ok().filter(|r| r.len() == size * 2 && at < end)?;
        let (len, start) = (num_be(&row[..size]), num_be(&row[size..]));
        let start = if long { start as i64 } else { start as u32 as i32 as i64 };
        match (start, from) {
            // Пустой промежуток в начале.
            (-1, None) => wait += len as i64,
            (0.., None) => from = Some(start),
            _ => return None,
        }
    }
    let real = |t: i64, scale: u64| (t as i128 * 10_000_000 / scale as i128) as i64;
    Some(real(from.unwrap_or(0), own) - real(wait, movie))
}

fn track(d: &mut Disk, at: u64, end: u64, movie: u64) -> Option<Track> {
    let trak = boxes(d, at, end)?;
    let mdia = find(&trak, b"mdia").and_then(|b| boxes(d, b.0, b.1))?;
    let (h, _) = find(&mdia, b"mdhd")?;
    let long = d.peek(h, 1).ok()?.first()? == &1;
    let scale = num_be(d.peek(h + if long { 20 } else { 12 }, 4).ok()?).max(1);
    let edit = find(&trak, b"edts").and_then(|b| boxes(d, b.0, b.1)).and_then(|v| find(&v, b"elst"));
    let shift = shift(d, edit, movie, scale)?;
    let minf = find(&mdia, b"minf").and_then(|b| boxes(d, b.0, b.1))?;
    let stbl = find(&minf, b"stbl").and_then(|b| boxes(d, b.0, b.1))?;
    let (s, s_end) = find(&stbl, b"stsd")?;
    // Описание меняется посреди файла: редкость.
    if num_be(d.peek(s + 4, 4).ok()?) != 1 {
        return None;
    }
    let (code, e, e_end) = boxes(d, s + 8, s_end)?.into_iter().next()?;
    let (kind, conf) = match &code {
        b"avc1" | b"avc3" => (MFVideoFormat_H264, b"avcC"),
        b"hvc1" | b"hev1" => (MFVideoFormat_HEVC, b"hvcC"),
        b"av01" => (MFVideoFormat_AV1, b"av1C"),
        b"vp09" => (MFVideoFormat_VP90, b"vpcC"),
        b"mp4a" => (MFAudioFormat_AAC, b"esds"),
        b"ac-3" => (MFAudioFormat_Dolby_AC3, b"dac3"),
        b"ec-3" => (MFAudioFormat_Dolby_DDPlus, b"dec3"),
        b"Opus" => (MFAudioFormat_Opus, b"dOps"),
        b"fLaC" => (MFAudioFormat_FLAC, b"dfLa"),
        b"alac" => (MFAudioFormat_ALAC, b"alac"),
        _ => return None,
    };
    let video = crate::demux::is_video(&kind);
    let mut private = vec![];
    if video {
        let inner = boxes(d, e + 78, e_end)?;
        let (a, b) = find(&inner, conf)?;
        private.resize((b - a).min(1 << 16) as usize, 0);
        d.read(a, &mut private).ok()?;
    }
    let (mut lead, nal) = crate::demux::lead(&kind, &private)?;
    if kind == MFVideoFormat_AV1 {
        // В MP4 настройки всегда есть в самих кадрах.
        lead.clear();
    }
    let (z, _) = find(&stbl, b"stsz")?;
    let same = num_be(d.peek(z + 4, 4).ok()?) as u32;
    let count = num_be(d.peek(z + 8, 4).ok()?) as u32;
    let mut sizes = Table::new(d, None, 4)?;
    if same == 0 {
        sizes = Table { d: d.again(4096), at: z + 12, n: count, row: 4 };
    }
    let big = find(&stbl, b"co64");
    let keys = find(&stbl, b"stss");
    let mut r = Reel {
        file: d.size,
        scale: scale as i64,
        shift,
        video,
        count,
        same,
        sizes,
        spans: Runs::new(Table::new(d, find(&stbl, b"stts"), 8)?),
        shifts: Runs::new(Table::new(d, find(&stbl, b"ctts"), 8)?),
        packs: Table::new(d, find(&stbl, b"stsc"), 12)?,
        chunks: Table::new(d, big.or(find(&stbl, b"stco")), if big.is_some() { 8 } else { 4 })?,
        all_keys: keys.is_none(),
        keys: Table::new(d, keys, 4)?,
        i: 0,
        dts: 0,
        chunk: 0,
        pack: 0,
        left: 0,
        at: 0,
        key: 0,
    };
    r.rewind();
    // Кадров может не быть вовсе, а таблицы бывают испорчены.
    if count > 0 {
        r.next().ok()??;
        r.rewind();
    }
    Some(Track { kind, lead, nal, strip: vec![], cursor: Box::new(r) })
}

/// Чтение одной дорожки.
struct Reel {
    file: u64,
    scale: i64,
    /// Дорожку показывают раньше записанного: на задержку кадров вперёд или на разгон звука.
    shift: i64,
    video: bool,
    count: u32,
    /// Размер всех кадров, если он одинаковый.
    same: u32,
    sizes: Table,
    spans: Runs,
    shifts: Runs,
    packs: Table,
    chunks: Table,
    all_keys: bool,
    keys: Table,
    /// Следующий кадр, его время по порядку записи и место в файле.
    i: u32,
    dts: i64,
    chunk: u32,
    pack: u32,
    /// Сколько кадров осталось в текущем куске.
    left: u32,
    at: u64,
    /// Первая строка таблицы ключевых кадров не раньше i.
    key: u32,
}

type Place = (u32, i64, u32, u32, u32, u64, u32, (u32, u32, u32), (u32, u32, u32));

impl Reel {
    fn rewind(&mut self) {
        (self.i, self.dts, self.chunk, self.pack, self.left, self.at, self.key) = (0, 0, 0, 0, 0, 0, 0);
        self.spans.rewind();
        self.shifts.rewind();
    }
    /// Всё, что меняется от кадра к кадру: чтобы вернуться сюда же.
    fn place(&self) -> Place {
        (self.i, self.dts, self.chunk, self.pack, self.left, self.at, self.key, (self.spans.i, self.spans.left, self.spans.value), (self.shifts.i, self.shifts.left, self.shifts.value))
    }
    fn back(&mut self, p: Place) {
        (self.i, self.dts, self.chunk, self.pack, self.left, self.at, self.key) = (p.0, p.1, p.2, p.3, p.4, p.5, p.6);
        (self.spans.i, self.spans.left, self.spans.value) = p.7;
        (self.shifts.i, self.shifts.left, self.shifts.value) = p.8;
    }
    fn time(&self, t: i64) -> i64 {
        (t as i128 * 10_000_000 / self.scale as i128) as i64
    }

    /// Сведения о следующем кадре; размер читаем, только если он нужен.
    fn step(&mut self) -> Result<Option<Packet>> {
        if self.i >= self.count {
            return Ok(None);
        }
        while self.left == 0 {
            // Строка: первый кусок (с единицы), сколько в каждом кадров, описание.
            while self.pack + 1 < self.packs.n && self.packs.get(self.pack + 1, 0, 4)? <= self.chunk as u64 + 1 {
                self.pack += 1;
            }
            if self.chunk >= self.chunks.n {
                return Ok(None);
            }
            self.left = self.packs.get(self.pack, 4, 4)? as u32;
            self.at = self.chunks.get(self.chunk, 0, self.chunks.row as usize)?;
            self.chunk += 1;
        }
        if self.at > self.file {
            return Ok(None);
        }
        let size = if self.same > 0 { self.same } else { self.sizes.get(self.i, 0, 4)? as u32 };
        let (span, shift) = (self.spans.next()?, self.shifts.next()? as i32);
        let mut key = self.all_keys;
        while !key && self.key < self.keys.n {
            let k = self.keys.get(self.key, 0, 4)?;
            key = k == self.i as u64 + 1;
            if k > self.i as u64 {
                break;
            }
            self.key += 1;
        }
        let p = Packet { at: self.at, size, key, ts: self.time(self.dts + shift as i64) - self.shift, len: self.time(span as i64) };
        self.at = self.at.saturating_add(size as u64);
        (self.i, self.left, self.dts) = (self.i + 1, self.left - 1, self.dts + span as i64);
        Ok(Some(p))
    }
}

impl Cursor for Reel {
    fn next(&mut self) -> Result<Option<Packet>> {
        // Недокачанный файл: дальше кадров нет.
        Ok(self.step()?.filter(|p| p.at.checked_add(p.size as u64).is_some_and(|e| e <= self.file)))
    }

    fn seek(&mut self, t: i64) -> Result<()> {
        self.rewind();
        if t <= 0 {
            return Ok(());
        }
        let t = if self.video { t } else { t - RUN_UP };
        let mut to = self.place();
        loop {
            let here = self.place();
            let Some(p) = self.step()? else { break };
            if p.ts > t && self.time(self.dts) - self.shift > t {
                break;
            }
            if p.key && p.ts <= t {
                to = here;
            }
        }
        self.back(to);
        Ok(())
    }
}
