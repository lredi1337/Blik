//! Тишина, которую сжатие добавляет к началу и концу трека: из-за неё между песнями альбома слышны паузы.
//! Сколько её, записано в самом файле.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Сколько секунд лишнего в начале и в конце того, что отдаёт декодер Windows.
pub fn edges(p: &Path) -> (f64, f64) {
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let get = || -> Option<(f64, f64)> {
        let mut f = File::open(p).ok()?;
        match ext.as_str() {
            "mp3" => {
                let mut b = [0u8; 10];
                f.read_exact(&mut b).ok()?;
                // Перед звуком бывает описание с обложкой.
                let at = if &b[..3] == b"ID3" { 10 + b[6..10].iter().fold(0, |a, x| a << 7 | (*x & 127) as u64) } else { 0 };
                f.seek(SeekFrom::Start(at)).ok()?;
                let mut b = vec![];
                f.take(4096).read_to_end(&mut b).ok()?;
                mp3(&b)
            }
            "m4a" | "mp4" | "m4b" | "aac" => {
                let end = f.seek(SeekFrom::End(0)).ok()?;
                let (at, len) = child(&mut f, 0, end, b"moov")?;
                mp4(&mut f, at, at + len)
            }
            "opus" => {
                let end = f.seek(SeekFrom::End(0)).ok()?;
                let from = end.saturating_sub(1 << 17);
                opus(&load(&mut f, (from, end - from), 1 << 17)?)
            }
            _ => None,
        }
    };
    // Больше кодеры не добавляют: значит, число испорчено.
    get().filter(|(a, b)| (0.0..0.25).contains(a) && (0.0..0.25).contains(b)).unwrap_or_default()
}

/// Первый кадр MP3 с пометкой кодера LAME.
fn mp3(b: &[u8]) -> Option<(f64, f64)> {
    let i = b.windows(2).position(|w| w[0] == 0xff && w[1] & 0xe6 == 0xe2)?;
    let h = b.get(i..i + 4)?;
    let first = h[1] >> 3 & 3 == 3;
    let rate = [44100, 48000, 32000].get((h[2] >> 2 & 3) as usize)? / [4, 1, 2, 1][(h[1] >> 3 & 3) as usize];
    let mono = h[3] >> 6 == 3;
    let at = i + 4 + [[32, 17], [17, 9]][!first as usize][mono as usize];
    let t = b.get(at..)?;
    let info = t.starts_with(b"Info");
    if !info && !t.starts_with(b"Xing") {
        return None;
    }
    let flags = *t.get(7)?;
    let lame = 8 + [4, 4, 100, 4].iter().enumerate().filter(|(n, _)| flags >> n & 1 == 1).map(|(_, l)| l).sum::<usize>();
    let v = t.get(lame + 21..lame + 24)?;
    if !t[lame].is_ascii_alphabetic() {
        return None;
    }
    let (delay, pad) = ((v[0] as u32) << 4 | v[1] as u32 >> 4, (v[1] as u32 & 15) << 8 | v[2] as u32);
    // Декодер Windows сам убирает 528 кадров своей задержки, а служебный кадр «Info» играет как тишину.
    let extra = if info { if first { 1152 } else { 576 } } else { 0 };
    Some(((delay + 1 + extra) as f64 / rate as f64, pad.saturating_sub(529) as f64 / rate as f64))
}

/// Конец файла Opus: последняя страница говорит, сколько звука на ней настоящего, остальное добавил кодер.
/// Начало Windows убирает сама.
fn opus(b: &[u8]) -> Option<(f64, f64)> {
    let pages: Vec<usize> = b.windows(5).enumerate().filter(|(_, w)| *w == b"OggS\0").map(|(i, _)| i).collect();
    let [.., prev, last] = pages[..] else { return None };
    let time = |i: usize| Some(i64::from_le_bytes(b.get(i + 6..i + 14)?.try_into().ok()?));
    let n = *b.get(last + 26)? as usize;
    let sizes = b.get(last + 27..last + 27 + n)?;
    let mut data = b.get(last + 27 + n..)?;
    // Кусок, начатый на прошлой странице, пропускаем только в счёте вида, а не длины.
    let (mut long, mut size, mut whole, mut each) = (0, 0, b[last + 5] & 1 == 0, 0);
    for s in sizes {
        size += *s as usize;
        if *s < 255 {
            let p = data.get(..size)?;
            if whole && size > 0 {
                let k = p[0] as usize >> 3;
                let one = if k < 12 { [480, 960, 1920, 2880][k & 3] } else if k < 16 { [480, 960][k & 1] } else { [120, 240, 480, 960][k & 3] };
                each = one * match p[0] & 3 {
                    0 => 1,
                    3 => *p.get(1)? as i64 & 63,
                    _ => 2,
                };
            }
            long += each;
            data = &data[size..];
            (size, whole) = (0, true);
        }
    }
    let pad = time(prev)? + long - time(last)?;
    (time(prev)? > 0 && pad >= 0).then_some((0.0, pad as f64 / 48000.0))
}

/// Ищет вложенный блок MP4: где начинается его содержимое и сколько его.
fn child(f: &mut File, mut at: u64, end: u64, name: &[u8; 4]) -> Option<(u64, u64)> {
    for _ in 0..4096 {
        if at + 8 > end {
            return None;
        }
        let mut b = [0u8; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut b[..8]).ok()?;
        let (mut len, mut head) = (u32::from_be_bytes(b[..4].try_into().unwrap()) as u64, 8);
        if len == 1 {
            f.read_exact(&mut b[8..]).ok()?;
            (len, head) = (u64::from_be_bytes(b[8..].try_into().unwrap()), 16);
        } else if len == 0 {
            len = end - at;
        }
        if len < head || len > end - at {
            return None;
        }
        if &b[4..8] == name {
            return Some((at + head, len - head));
        }
        at += len;
    }
    None
}

fn load(f: &mut File, (at, len): (u64, u64), most: u64) -> Option<Vec<u8>> {
    let mut b = vec![];
    f.seek(SeekFrom::Start(at)).ok()?;
    f.take(len.min(most)).read_to_end(&mut b).ok()?;
    Some(b)
}

fn mp4(f: &mut File, at: u64, end: u64) -> Option<(f64, f64)> {
    let be = |b: &[u8], i: usize| Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as u64);
    // Масштаб времени и длина; у второй версии блока числа вдвое шире.
    let clock = |b: &[u8]| -> Option<(f64, u64)> { if b.first()? == &1 { Some((be(b, 20)? as f64, be(b, 24)? << 32 | be(b, 28)?)) } else { Some((be(b, 12)? as f64, be(b, 16)?)) } };
    let head = child(f, at, end, b"mvhd").and_then(|p| load(f, p, 64))?;
    let (movie, _) = clock(&head)?;
    let mut from = at;
    let (track, last) = loop {
        let (a, n) = child(f, from, end, b"trak")?;
        let (m, l) = child(f, a, a + n, b"mdia")?;
        let kind = child(f, m, m + l, b"hdlr").and_then(|p| load(f, p, 12))?;
        if kind.get(8..12) == Some(b"soun") {
            break (a, a + n);
        }
        from = a + n;
    };
    let (m, l) = child(f, track, last, b"mdia")?;
    let (rate, long) = child(f, m, m + l, b"mdhd").and_then(|p| load(f, p, 64)).and_then(|b| clock(&b))?;
    // iTunes пишет задержку словами: « 00000000 00000840 000001CA 00000000003F31F6».
    let tags = child(f, at, end, b"udta").and_then(|(a, n)| child(f, a, a + n, b"meta")).and_then(|(a, n)| child(f, a + 4, a + n, b"ilst")).and_then(|(a, n)| {
        let mut from = a;
        loop {
            let p = child(f, from, a + n, b"----")?;
            let b = load(f, p, 1024)?;
            if let Some(i) = b.windows(8).position(|w| w == b"iTunSMPB") {
                let text: String = b[i + 8..].iter().skip_while(|c| **c != b' ').map(|c| *c as char).collect();
                let v: Vec<u64> = text.split(' ').filter_map(|x| u64::from_str_radix(x, 16).ok()).collect();
                return (v.len() > 2).then(|| (v[1], v[2]));
            }
            from = p.0 + p.1;
        }
    });
    if let Some((a, b)) = tags {
        return Some((a as f64 / rate, b as f64 / rate));
    }
    let edit = child(f, track, last, b"edts").and_then(|(a, n)| child(f, a, a + n, b"elst")).and_then(|p| load(f, p, 64))?;
    let (seg, skip) = if edit.first()? == &1 { (be(&edit, 8)? << 32 | be(&edit, 12)?, be(&edit, 20)?) } else { (be(&edit, 8)?, be(&edit, 12)?) };
    if be(&edit, 4)? != 1 || skip >= 1 << 31 || rate <= 0.0 || movie <= 0.0 {
        return None;
    }
    // Последний кадр кодер дополняет до целого: длина целых кадров против настоящей.
    let (t, tl) = child(f, m, m + l, b"minf").and_then(|(a, n)| child(f, a, a + n, b"stbl"))?;
    let count = child(f, t, t + tl, b"stsz").and_then(|p| load(f, p, 12)).and_then(|b| be(&b, 8))?;
    let step = child(f, t, t + tl, b"stts").and_then(|p| load(f, p, 16)).and_then(|b| be(&b, 12))?;
    let full = count * step;
    let real = if long < full { long.saturating_sub(skip) as f64 / rate } else { (seg as f64 / movie).min(full.saturating_sub(skip) as f64 / rate) };
    Some((skip as f64 / rate, (full as f64 - skip as f64) / rate - real))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn opus_tail() {
        let page = |time: i64, flags: u8, packets: usize| {
            let mut b = b"OggS\0".to_vec();
            b.push(flags);
            b.extend(time.to_le_bytes());
            b.extend([0; 12]);
            b.push(packets as u8);
            b.extend(vec![3u8; packets]);
            // Полный звук, 20 мс, один кадр.
            b.extend([0xfcu8, 0, 0].repeat(packets));
            b
        };
        let f = [page(48000, 0, 50), page(48000 + 960 + 300, 4, 2)].concat();
        assert_eq!(opus(&f), Some((0.0, 660.0 / 48000.0)));
        assert_eq!(opus(&f[..60]), None);
        assert_eq!(opus(&f[..f.len() - 2]), None);
    }

    #[test]
    fn reads_edges() {
        let mut b = vec![0u8; 300];
        b[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
        b[36..40].copy_from_slice(b"Xing");
        b[43] = 15;
        b[156..160].copy_from_slice(b"LAME");
        // Задержка 576, хвост 1311.
        b[177..180].copy_from_slice(&[0x24, 0x05, 0x1f]);
        assert_eq!(mp3(&b), Some((577.0 / 44100.0, 782.0 / 44100.0)));
        b[36..40].copy_from_slice(b"Info");
        assert_eq!(mp3(&b), Some((1729.0 / 44100.0, 782.0 / 44100.0)));
        b[36] = 0;
        assert_eq!((mp3(&b), mp3(&[]), mp3(&[0xff; 9]), edges(Path::new("нет.mp3"))), (None, None, None, (0.0, 0.0)));
    }
}
