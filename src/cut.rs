//! Точная вырезка A–B. Без перекодирования видео можно резать только по ключевым кадрам,
//! поэтому кусочки от A до первого ключевого кадра и от последнего до B кодируем заново,
//! а середину берём как есть. Результат проверяем; не сошлось, перекодируем весь фрагмент.

use crate::ff;
use std::path::{Path, PathBuf};

/// Кадр в файле: время, ключевой ли он и идёт ли на экран.
type Frame = (f64, bool, bool);

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        // Папка своя, с номером процесса в имени.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Кадры в том порядке, в каком записаны.
fn frames(s: &str) -> Vec<Frame> {
    s.lines().filter_map(|l| l.split_once(',').and_then(|(t, f)| Some((t.trim().parse().ok()?, f.starts_with('K'), !f.contains('D'))))).collect()
}

/// Что взять из фрагмента как есть.
#[derive(Debug, PartialEq)]
struct Middle {
    /// Время первого ключевого кадра и откуда снова кодировать.
    from: f64,
    till: f64,
    /// Сколько кадров копировать подряд, без ненужных после первого ключевого.
    count: usize,
}

fn middle(v: &[Frame], a: f64, b: f64) -> Option<Middle> {
    let keys: Vec<usize> = (0..v.len()).filter(|i| v[*i].1 && v[*i].0 >= a - 0.001 && v[*i].0 < b).collect();
    let (&first, &last) = (keys.first()?, keys.last()?);
    // Кадры после ключевого, которые показывают до него: им нужны и прежние кадры, поэтому копия их не удержит.
    let next = (last + 1..v.len()).find(|i| v[*i].1).unwrap_or(v.len());
    let till = v[last + 1..next].iter().map(|f| f.0).fold(v[last].0, f64::min);
    (till - v[first].0 > 0.5).then(|| Middle { from: v[first].0, till, count: v[first..last].iter().filter(|f| f.0 >= v[first].0).count() })
}

fn coder(codec: &str, pix: &str) -> Option<Vec<&'static str>> {
    match codec {
        "h264" if !pix.contains("10") => Some(vec!["-c:v", "libx264", "-preset", "medium", "-crf", "15"]),
        "hevc" => Some(vec!["-c:v", "libx265", "-preset", "medium", "-crf", "17", "-x265-params", "log-level=error:open-gop=0"]),
        _ => None,
    }
}

/// Возвращает файл и правда ли, что середина осталась нетронутой.
pub fn exact(path: &Path, a: f64, b: f64, info: &ff::Info) -> Option<(PathBuf, bool)> {
    let run = |args: Vec<String>| ff::tool_run("ffmpeg.exe", &args);
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let src = path.to_str()?.to_string();
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let ext = if matches!(ext.as_str(), "mp4" | "m4v" | "mov") { ext.as_str() } else { "mkv" };
    let time = |t: f64| crate::files::time(t).replace(':', "-");
    let name = format!("{} {}–{}", path.file_stem()?.to_string_lossy(), time(a), time(b));
    let out = crate::files::free(path.parent()?, &name, ext)?;
    let to = out.to_str()?.to_string();
    let dir = Tmp(std::env::temp_dir().join(format!("blik-cut-{}", std::process::id())));
    std::fs::create_dir_all(&dir.0).ok()?;

    let list = ff::tool_run("ffprobe.exe", &s(&["-v", "error", "-select_streams", "V:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", "-read_intervals", &format!("{a:.3}%{:.3}", b + 1.0), &src]))?;
    let all = frames(&list);
    let within = |x: f64, y: f64| all.iter().filter(|f| f.2 && f.0 >= x - 0.001 && f.0 < y - 0.001).count();
    let want = within(a, b);
    let half = 0.5 / info.full_fps.max(1.0);
    // Без дорожки, которую MP4 не примет, обойдёмся; звук и субтитры не перекодируем.
    let sound = ["-map", "1:a?", "-c:a", "copy"];
    let good = |n: usize| {
        let r = ff::tool_run("ffprobe.exe", &s(&["-v", "error", "-count_frames", "-select_streams", "V:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0", &to]));
        r.and_then(|r| r.trim().trim_end_matches(',').parse::<usize>().ok()).is_some_and(|got| got == n) && ff::clean(&to)
    };

    let smart = || -> Option<()> {
        let mut enc = coder(&info.codec, &info.pix)?;
        enc.extend(["-pix_fmt", &info.pix].iter().map(|x| &*Box::leak(x.to_string().into_boxed_str())));
        let m = middle(&all, a, b)?;
        let form = if info.codec == "h264" { "h264" } else { "hevc" };
        let mut parts = vec![];
        // Время кадров из голого потока не прочесть, поэтому между собой куски сцепляем через MPEG-TS.
        for (n, from, till, copy) in [(0, a, m.from, false), (1, m.from, m.till, true), (2, m.till, b, false)] {
            let count = if copy { m.count } else { within(from, till) };
            if count == 0 {
                continue;
            }
            let f = dir.0.join(format!("{n}.ts"));
            let mut v = s(&["-v", "error", "-nostdin", "-y", "-ss", &format!("{:.4}", (from - half).max(0.0)), "-i", &src, "-map", "0:V:0", "-an", "-sn", "-dn"]);
            if copy {
                // Для видео с B-кадрами ffmpeg сам отступает назад на 0,13 с.
                v = s(&["-v", "error", "-nostdin", "-y", "-copyts", "-ss", &format!("{:.4}", from + half + 0.14), "-i", &src, "-map", "0:V:0", "-an", "-sn", "-dn"]);
                v.extend(s(&["-c:v", "copy", "-bsf:v", &format!("{form}_mp4toannexb,noise=drop='lt(pts\\,startpts)'")]));
            } else {
                v.extend(enc.iter().map(|x| x.to_string()));
            }
            v.extend(s(&["-frames:v", &count.to_string(), "-muxdelay", "0", "-muxpreload", "0", "-f", "mpegts", f.to_str()?]));
            run(v)?;
            if copy {
                // Тот ли это кусок: ошибись ffmpeg ключевым кадром, картинка была бы чужой.
                let t = ff::tool_run("ffprobe.exe", &s(&["-v", "error", "-show_entries", "packet=pts_time", "-read_intervals", "%+#1", "-of", "csv=p=0", f.to_str()?]))?;
                let t: f64 = t.trim().trim_end_matches(',').parse().ok()?;
                (t - from).abs().le(&half).then_some(())?;
            }
            // Длина куска от его первого кадра, а не от отметки: она может попасть между кадрами.
            let start = |t: f64| all.iter().filter(|f| f.2 && f.0 >= t - 0.001).map(|f| f.0).fold(f64::MAX, f64::min).min(b);
            parts.push((f, start(till) - start(from)));
        }
        let text: String = parts.iter().map(|(f, d)| format!("file '{}'\nduration {d:.6}\n", f.to_string_lossy().replace('\\', "/").replace('\'', "'\\''"))).collect();
        let list = dir.0.join("list.txt");
        std::fs::write(&list, text).ok()?;
        // MPEG-TS начинает не с нуля: сдвигаем, иначе звук уйдёт вперёд.
        let zero = ff::tool_run("ffprobe.exe", &s(&["-v", "error", "-f", "concat", "-safe", "0", "-show_entries", "packet=pts_time", "-read_intervals", "%+#8", "-of", "csv=p=0", list.to_str()?]))?;
        let zero = zero.lines().filter_map(|l| l.trim_end_matches(',').parse::<f64>().ok()).fold(f64::MAX, f64::min);
        let lead = all.iter().filter(|f| f.2 && f.0 >= a - 0.001).map(|f| f.0).fold(f64::MAX, f64::min) - a;
        let mut v = s(&["-v", "error", "-nostdin", "-y", "-itsoffset", &format!("{:.6}", lead - zero), "-f", "concat", "-safe", "0", "-i", list.to_str()?, "-ss", &format!("{a:.4}"), "-t", &format!("{:.4}", b - a), "-i", &src, "-map", "0:v:0", "-copypriorss", "0"]);
        v.extend(s(&sound));
        if ext == "mkv" {
            v.extend(s(&["-map", "1:s?", "-c:s", "copy"]));
        }
        v.extend(s(&["-c:v", "copy", "-avoid_negative_ts", "make_zero", &to]));
        run(v)?;
        good(want).then_some(())
    };
    if smart().is_some() {
        return Some((out, true));
    }
    // Весь фрагмент заново: дольше, зато подходит для любого кодека.
    let mut enc = coder(&info.codec, &info.pix).unwrap_or_else(|| if info.hdr { coder("hevc", "").unwrap() } else { coder("h264", "").unwrap() });
    if !info.hdr && !enc.contains(&"libx265") {
        enc.extend(["-pix_fmt", "yuv420p"]);
    }
    for all_sound in [true, false] {
        let mut v = s(&["-v", "error", "-nostdin", "-y", "-ss", &format!("{:.4}", (a - half).max(0.0)), "-i", &src, "-t", &format!("{:.4}", b - a), "-map", "0:V:0", "-map", if all_sound { "0:a?" } else { "0:a:0?" }, "-copypriorss", "0"]);
        v.extend(enc.iter().map(|x| x.to_string()));
        v.extend(s(if all_sound { &["-c:a", "copy"] } else { &["-c:a", "aac", "-b:a", "256k"] }));
        v.push(to.clone());
        if run(v).is_some() && std::fs::metadata(&out).is_ok_and(|m| m.len() > 1000) {
            return Some((out, false));
        }
    }
    let _ = std::fs::remove_file(&out);
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits() {
        let v = frames("2.0,K__\n1.96,__\n2.08,___\n2.04,_D_\n6.0,K__\n10,K_\nмусор\n");
        assert_eq!(v, [(2.0, true, true), (1.96, false, true), (2.08, false, true), (2.04, false, false), (6.0, true, true), (10.0, true, true)]);
        assert_eq!(middle(&v, 1.0, 11.0), Some(Middle { from: 2.0, till: 10.0, count: 4 }));
        // Перед вторым ключевым есть кадр, который записан после него.
        let open = frames("2,K__\n3,__\n6,K__\n5.9,__\n7,__\n");
        assert_eq!(middle(&open, 1.0, 9.0), Some(Middle { from: 2.0, till: 5.9, count: 2 }));
        assert_eq!(middle(&v, 3.0, 9.0), None);
        assert_eq!(middle(&v, 11.0, 12.0), None);
    }

    /// Настоящие файлы: BLIK_CUT="файл;от;до".
    #[test]
    #[ignore]
    fn cuts_real() {
        for l in std::env::var("BLIK_CUT").unwrap().split('|') {
            let v: Vec<&str> = l.split(';').collect();
            let i = ff::probe(Path::new(v[0])).unwrap();
            println!("{} -> {:?}", v[0], exact(Path::new(v[0]), v[1].parse().unwrap(), v[2].parse().unwrap(), &i));
        }
    }

    /// BLIK_DARK="файл": что будет пропущено.
    #[test]
    #[ignore]
    fn finds_real_dark() {
        let p = std::env::var("BLIK_DARK").unwrap();
        let d = ff::probe(Path::new(&p)).unwrap().duration;
        println!("{:?}", crate::dark::find(Path::new(&p), d, &ff::Job::default()));
    }
}
