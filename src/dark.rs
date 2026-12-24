//! Находит в фильме длинные чёрные и тихие куски.
//! Сначала смотрим одни ключевые кадры всего файла, это быстро; потом точно меряем найденные места.

use crate::ff::{self, Job};
use std::path::Path;

/// Короче этого пропускать незачем, с.
const SHORT: f64 = 2.0;
/// Столько мест проверяем точно, не больше.
const MOST: usize = 60;

/// Значения вида «имя=число» из вывода фильтров, вместе со временем кадра.
fn numbers<'a>(s: &'a str, name: &'a str) -> impl Iterator<Item = (f64, f64)> + 'a {
    let mut t = 0.0;
    s.lines().filter_map(move |l| {
        if let Some(v) = l.split_once("pts_time:").and_then(|x| x.1.split_whitespace().next()?.parse().ok()) {
            t = v;
        }
        let v = l.trim().strip_prefix(name)?.strip_prefix('=')?.parse().ok()?;
        Some((t, v))
    })
}

/// Промежутки между соседними ключевыми кадрами, где картинка может быть чёрной; keys: время и доля чёрного, %.
fn rough(keys: &[(f64, f64)], end: f64) -> Vec<(f64, f64)> {
    let mut v: Vec<(f64, f64)> = vec![];
    for (i, _) in keys.iter().enumerate().filter(|(_, k)| k.1 >= 98.0) {
        let a = if i > 0 { keys[i - 1].0 } else { 0.0 };
        let b = keys.get(i + 1).map_or(end, |k| k.0);
        match v.last_mut() {
            Some(l) if a <= l.1 => l.1 = b,
            _ => v.push((a, b)),
        }
    }
    v.retain(|(a, b)| b - a > SHORT);
    v.truncate(MOST);
    v
}

/// Пары «начало, конец» из вывода blackdetect и silencedetect; что не кончилось, тянется до end.
fn pairs(s: &str, from: &str, to: &str, end: f64) -> Vec<(f64, f64)> {
    let ends: Vec<f64> = numbers(s, to).map(|x| x.1).collect();
    numbers(s, from).map(|x| x.1).map(|a| (a, ends.iter().copied().find(|b| *b > a).unwrap_or(end))).collect()
}

fn both(a: &[(f64, f64)], b: &[(f64, f64)]) -> Vec<(f64, f64)> {
    a.iter().flat_map(|x| b.iter().map(|y| (x.0.max(y.0), x.1.min(y.1)))).filter(|x| x.1 - x.0 >= SHORT).collect()
}

pub fn find(path: &Path, duration: f64, job: &Job) -> Vec<(f64, f64)> {
    let look = "scale=160:-2,blackframe=amount=0:threshold=28,metadata=mode=print:key=lavfi.blackframe.pblack:file=-";
    let Some(s) = ff::filter(path, None, &["-skip_frame", "nokey"], &["-map", "0:V:0", "-an", "-sn", "-fps_mode", "passthrough", "-vf", look], job) else { return vec![] };
    let keys: Vec<(f64, f64)> = numbers(&s, "lavfi.blackframe.pblack").collect();
    let mut all = vec![];
    for (a, b) in rough(&keys, duration) {
        let run = |args: &[&str]| ff::filter(path, Some((a, b - a + 0.5)), &[], args, job);
        let Some(s) = run(&["-map", "0:V:0", "-an", "-sn", "-vf", "scale=160:-2,blackdetect=d=1.5:pic_th=0.98:pix_th=0.06,metadata=mode=print:file=-"]) else { break };
        let len = b - a + 0.5;
        let black = pairs(&s, "lavfi.black_start", "lavfi.black_end", len);
        if black.is_empty() {
            continue;
        }
        let quiet = match run(&["-map", "0:a:0?", "-vn", "-sn", "-af", "silencedetect=n=-50dB:d=1.5:m=0,ametadata=mode=print:file=-"]) {
            // Звука нет вовсе: тихо везде.
            Some(s) if !s.contains("pts_time:") => vec![(0.0, len)],
            Some(s) => pairs(&s, "lavfi.silence_start", "lavfi.silence_end", len),
            None => break,
        };
        // Края оставляем: из темноты картинка должна выйти сама.
        all.extend(both(&black, &quiet).into_iter().map(|(x, y)| (a + x + 0.3, (a + y - 0.2).min(duration - 0.3))).filter(|x| x.1 - x.0 > 1.0));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_dark() {
        let s = "frame:0 pts:0 pts_time:0\nlavfi.blackframe.pblack=3\nframe:1 pts:9 pts_time:4.5\nlavfi.blackframe.pblack=100\n";
        assert_eq!(numbers(s, "lavfi.blackframe.pblack").collect::<Vec<_>>(), [(0.0, 3.0), (4.5, 100.0)]);
        let k = [(0.0, 3.0), (4.0, 100.0), (8.0, 99.0), (12.0, 5.0), (13.0, 100.0), (14.0, 1.0), (30.0, 100.0)];
        assert_eq!(rough(&k, 40.0), [(0.0, 40.0)]);
        assert_eq!(rough(&k[..4], 40.0), [(0.0, 12.0)]);
        assert_eq!(rough(&[(0.0, 100.0), (1.0, 0.0)], 9.0), []);
        assert_eq!(pairs("lavfi.black_start=1.5\nlavfi.black_end=4\nlavfi.black_start=6", "lavfi.black_start", "lavfi.black_end", 9.0), [(1.5, 4.0), (6.0, 9.0)]);
        assert_eq!(both(&[(1.0, 5.0), (6.0, 9.0)], &[(2.0, 7.0)]), [(2.0, 5.0)]);
    }
}
