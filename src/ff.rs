//! Запасной движок: внешний ffmpeg.exe. Запускается только для файлов,
//! которые Windows не открывает. Кадры и звук идут через каналы (pipe).

use crate::look::Tone;
use crate::pics::Pics;
use crate::lang::{Label, track_no};
use crate::sound;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::Result;

const NO_WINDOW: u32 = 0x0800_0000;
use crate::pcm::RATE;

/// Ищет программу рядом с blik.exe, затем в PATH.
fn tool(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    exe.into_iter().chain(std::env::split_paths(&path)).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Первая строка `ffmpeg -version` без лишнего.
pub fn version() -> Option<String> {
    let mut c = Command::new(tool("ffmpeg.exe")?);
    let o = c.arg("-version").creation_flags(NO_WINDOW).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout).into_owned();
    Some(s.lines().next()?.strip_prefix("ffmpeg version ")?.split(' ').next()?.to_string())
}

/// Умеет ли ffmpeg отдавать кадры как есть, не выравнивая частоту: с версии 5.1.
fn keeps_times() -> bool {
    static NEW: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *NEW.get_or_init(|| {
        let v = version().unwrap_or_default();
        let mut n = v.trim_start_matches('n').split(['.', '-']).map(|p| p.parse::<u32>().ok());
        // Сборки прямо из исходников называются не числом.
        match (n.next().flatten(), n.next().flatten()) {
            (Some(a), b) => (a, b.unwrap_or(0)) >= (5, 1),
            _ => !v.is_empty(),
        }
    })
}

/// Время кадра из строки, которую о нём пишет ffmpeg.
fn stamp(l: &str) -> Option<f64> {
    l.split_once("pts_time:")?.1.split_whitespace().next()?.parse().ok()
}

pub fn available() -> bool {
    tool("ffmpeg.exe").is_some() && tool("ffprobe.exe").is_some()
}

/// Дорожка звука или субтитров; номер это место в списке своего вида.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// Отдельный файл со звуком; None: дорожка внутри видео.
    pub file: Option<PathBuf>,
    pub label: Label,
    pub codec: String,
    /// Помечена в файле как основная.
    pub main: bool,
    /// Для окошка статистики: каналы, частота и поток; нули и пустая строка: неизвестно.
    pub ways: String,
    pub hz: u32,
    pub bps: u32,
}
impl Track {
    /// Субтитры Blu-ray и DVD это картинки.
    pub fn is_picture(&self) -> bool {
        is_picture(&self.codec)
    }
}

pub fn is_picture(codec: &str) -> bool {
    matches!(codec, "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub")
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub audios: Vec<Track>,
    pub subs: Vec<Track>,
    pub w: u32,
    pub h: u32,
    pub fps: f64,
    pub duration: f64,
    pub video: bool,
    pub audio: bool,
    pub codec: String,
    /// Профиль кодека, вид точек и поток видео.
    pub profile: String,
    pub pix: String,
    pub bps: u32,
    /// Больше Full HD: программно такое не вытянуть.
    pub big: bool,
    /// Размер кадра в файле, до уменьшения.
    pub full: (u32, u32),
    pub hdr: bool,
    /// Как записана яркость.
    pub tone: Tone,
    /// Частота кадров в файле, до уменьшения.
    pub full_fps: f64,
    /// Цвет записан вдвое реже яркости (4:2:0) и нет прозрачности.
    flat: bool,
    /// Цвета по BT.709, иначе по BT.601.
    pub hd: bool,
    /// Матрица цвета в файле не указана.
    guess: bool,
    /// Точки и цвета годятся как есть: без уменьшения scale не нужен, а он съедает половину работы.
    plain: bool,
    /// Кадры идут в NV12, а не в BGRA.
    pub yuv: bool,
    /// Записано чересстрочно; deint: разбирать на поля, кадров станет вдвое больше.
    fields: bool,
    pub deint: bool,
    /// Главы: начало в секундах и название.
    pub chapters: Vec<(f64, String)>,
    /// Шрифты для субтитров: номер вложения и размер в байтах.
    pub fonts: Vec<(usize, u64)>,
}

pub fn probe(path: &Path) -> Option<Info> {
    let mut c = Command::new(tool("ffprobe.exe")?);
    c.args(["-v", "error", "-of", "default", "-show_entries"])
        .arg("stream=codec_type,codec_name,field_order,width,height,avg_frame_rate,r_frame_rate,sample_aspect_ratio,color_transfer,pix_fmt,color_space,color_range,extradata_size,profile,sample_rate,channels,channel_layout,bit_rate:stream_tags=language,title,filename,mimetype,BPS:stream_disposition=attached_pic,default:stream_side_data=rotation,max_content:format=duration:chapter=start_time:chapter_tags=title")
        .arg("-i")
        .arg(path);
    parse(&String::from_utf8_lossy(&output(c, 60)?))
}

fn ratio(v: &str) -> Option<f64> {
    let (a, b) = v.split_once(['/', ':'])?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0.0 && b > 0.0).then(|| a / b)
}

/// Без предела: больше не бывает у самих текстур.
pub const ALL: (u32, u32) = (16384, 16384);

impl Info {
    /// Размер и частота вывода: не больше длинной и короткой стороны и частоты fps.
    pub fn limit(&mut self, (long, short): (u32, u32), fps: f64) {
        let (w, h) = (self.full.0.max(1) as f64, self.full.1.max(1) as f64);
        let k = (long as f64 / w.max(h)).min(short as f64 / w.min(h)).min(1.0);
        self.w = ((w * k / 2.0).round() as u32 * 2).max(2);
        self.h = ((h * k / 2.0).round() as u32 * 2).max(2);
        // Делим нацело: 50 кадров в 30 без рывков не превратить, а в 25 можно.
        let full = self.full_fps.clamp(1.0, 1000.0) * if self.deint { 2.0 } else { 1.0 };
        self.fps = full / (full / (fps * 1.02)).ceil().max(1.0);
        // Полный цвет сохраняем, пока канал его выдерживает.
        self.yuv = self.flat || self.hdr || self.rate(self.w, self.h, self.fps) * 4.0 > 1.2e9;
    }
    /// want: настройка, 0 не трогать, 1 только чересстрочное, 2 любое.
    pub fn set_fields(&mut self, want: u8) {
        self.deint = want == 2 || want == 1 && self.fields;
    }
    fn rate(&self, w: u32, h: u32, fps: f64) -> f64 {
        w as f64 * h as f64 * fps
    }
    /// Байт в кадре вывода.
    fn bytes(&self) -> usize {
        let n = self.w as usize * self.h as usize;
        // У HDR по два байта на точку.
        if self.yuv { n * 3 / 2 * (1 + self.hdr as usize) } else { n * 4 }
    }
}

/// «5.1», «2.0» и так далее.
fn ways(layout: &str, n: &str) -> String {
    let l = layout.split('(').next().unwrap_or("");
    match (l, n) {
        ("mono", _) | ("", "1") => "1.0".into(),
        ("stereo", _) | ("", "2") => "2.0".into(),
        ("" | "unknown", "" | "0") => String::new(),
        ("" | "unknown", n) => format!("{n}ch"),
        (l, _) => l.into(),
    }
}

fn parse(s: &str) -> Option<Info> {
    let mut i = Info::default();
    let mut extra = 0;
    for sect in s.split("[STREAM]").skip(1) {
        let sect = sect.split("[/STREAM]").next().unwrap_or("");
        let get = |k: &str| sect.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('='));
        // В MKV поток записан в свойствах, в остальных у самой дорожки.
        let bps = || get("bit_rate").and_then(|v| v.parse().ok()).or_else(|| get("TAG:BPS")?.parse().ok()).unwrap_or(0);
        let track = |n: usize| {
            let lang = get("TAG:language").filter(|l| *l != "und" && !l.is_empty());
            let no = lang.and_then(track_no);
            // Код языка, которого нет в нашем списке, показываем как есть.
            let parts = [lang.filter(|_| no.is_none()), get("TAG:title").filter(|t| !t.is_empty())];
            let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let label = Label { near: false, lang: no, n: if no.is_none() && text.is_empty() { n + 1 } else { 0 }, text };
            Track { file: None, label, codec: get("codec_name").unwrap_or("").into(), main: get("DISPOSITION:default") == Some("1"), ways: ways(get("channel_layout").unwrap_or(""), get("channels").unwrap_or("")), hz: get("sample_rate").and_then(|v| v.parse().ok()).unwrap_or(0), bps: bps() }
        };
        match get("codec_type") {
            Some("audio") => {
                i.audio = true;
                i.audios.push(track(i.audios.len()));
            }
            Some("subtitle") => i.subs.push(track(i.subs.len())),
            Some("attachment") => {
                let name = get("TAG:filename").unwrap_or("").to_ascii_lowercase();
                if [".ttf", ".otf", ".ttc"].iter().any(|e| name.ends_with(e)) || get("TAG:mimetype").is_some_and(|m| m.contains("font")) {
                    i.fonts.push((extra, get("extradata_size").and_then(|v| v.parse().ok()).unwrap_or(0)));
                }
                extra += 1;
            }
            Some("video") if !i.video && get("DISPOSITION:attached_pic") != Some("1") => {
                let w: f64 = get("width").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                let h: f64 = get("height").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if w < 1.0 || h < 1.0 {
                    continue;
                }
                let raw = (w * h) as u64;
                let (mut w, mut h) = (w * get("sample_aspect_ratio").and_then(ratio).unwrap_or(1.0), h);
                let rot: f64 = get("rotation").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if (rot.abs() as i32) % 180 == 90 {
                    (w, h) = (h, w);
                }
                i.big = w.max(h) > 1920.0 || w.min(h) > 1080.0;
                i.full = (w.round() as u32, h.round() as u32);
                let fps = get("avg_frame_rate").and_then(ratio).or_else(|| get("r_frame_rate").and_then(ratio)).unwrap_or(25.0);
                i.full_fps = fps;
                i.fields = matches!(get("field_order"), Some("tt" | "bb" | "tb" | "bt"));
                let pix = get("pix_fmt").unwrap_or("");
                i.flat = ["yuv420p", "yuvj420p", "nv12", "nv21", "p010", "p016", "gray"].iter().any(|p| pix.starts_with(p));
                let rgb = ["rgb", "bgr", "gbr", "pal", "argb", "abgr"].iter().any(|p| pix.starts_with(p));
                let space = get("color_space").unwrap_or("");
                i.guess = !rgb && matches!(space, "" | "unknown" | "unspecified");
                // Что не BT.601, ffmpeg сам приведёт к BT.709. Без пометки судим по размеру.
                i.hd = if i.guess { w.min(h) >= 720.0 } else { !matches!(space, "smpte170m" | "bt470bg" | "smpte240m" | "fcc") };
                let even = i.full.0 % 2 + i.full.1 % 2 == 0 && i.full.0 as u64 * i.full.1 as u64 == raw;
                i.plain = i.flat && even && !pix.starts_with("yuvj") && get("color_range") != Some("pc") && (i.guess || matches!(space, "bt709" | "smpte170m" | "bt470bg"));
                i.tone = match get("color_transfer") {
                    Some("smpte2084") => Tone::Pq(get("max_content").and_then(|v| v.parse().ok()).filter(|v| *v > 0.0).unwrap_or(1000.0)),
                    Some("arib-std-b67") => Tone::Hlg,
                    _ => Tone::Sdr,
                };
                i.hdr = i.tone != Tone::Sdr;
                i.limit(ALL, 240.0);
                i.codec = get("codec_name").unwrap_or("").into();
                i.profile = get("profile").filter(|p| !matches!(*p, "unknown" | "N/A" | "-99")).unwrap_or("").into();
                (i.pix, i.bps) = (pix.into(), bps());
                i.video = true;
            }
            _ => {}
        }
    }
    for c in s.split("[CHAPTER]").skip(1) {
        let c = c.split("[/CHAPTER]").next().unwrap_or("");
        let get = |k: &str| c.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('='));
        if let Some(t) = get("start_time").and_then(|v| v.parse::<f64>().ok()) {
            i.chapters.push((t.max(0.0), get("TAG:title").unwrap_or("").trim().into()));
        }
    }
    i.chapters.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Одна глава на весь файл ничего не делит.
    if i.chapters.len() < 2 {
        i.chapters.clear();
    }
    if let Some(f) = s.split("[FORMAT]").nth(1) {
        i.duration = f.lines().find_map(|l| l.trim().strip_prefix("duration=")?.parse().ok()).unwrap_or(0.0);
    }
    (i.video || i.audio).then_some(i)
}

/// Прогоняет файл или его кусок через фильтры и отдаёт то, что они напечатали.
pub fn filter(path: &Path, part: Option<(f64, f64)>, pre: &[&str], args: &[&str], job: &Job) -> Option<String> {
    let mut c = Command::new(tool("ffmpeg.exe")?);
    c.args(["-v", "error", "-nostdin", "-threads", "2"]).args(pre);
    if let Some((at, _)) = part {
        c.args(["-ss", &format!("{at:.3}")]);
    }
    c.arg("-i").arg(path);
    if let Some((_, len)) = part {
        c.args(["-t", &format!("{len:.3}")]);
    }
    // Работа не срочная: пусть не мешает воспроизведению.
    c.args(args).args(["-f", "null", "NUL"]).creation_flags(NO_WINDOW | 0x40).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut s = String::new();
    job.run(c)??.read_to_string(&mut s).ok()?;
    (!job.wait()).then_some(s)
}

/// Запускает программу из набора FFmpeg; None: она вернула ошибку.
pub fn tool_run(name: &str, args: &[String]) -> Option<String> {
    let o = Command::new(tool(name)?).args(args).creation_flags(NO_WINDOW | 0x4000).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// Весь ли файл декодируется без единой жалобы.
pub fn clean(path: &str) -> bool {
    let Some(exe) = tool("ffmpeg.exe") else { return false };
    let o = Command::new(exe).args(["-v", "error", "-nostdin", "-i", path, "-map", "0:V:0", "-fps_mode", "passthrough", "-enc_time_base", "1:90000", "-f", "null", "NUL"]).creation_flags(NO_WINDOW | 0x4000).stdin(Stdio::null()).output();
    o.is_ok_and(|o| o.status.success() && o.stderr.is_empty())
}

/// Ждёт программу и отдаёт её вывод, но не дольше secs: на испорченном файле
/// или пропавшем диске она может зависнуть навсегда.
fn output(mut c: Command, secs: u64) -> Option<Vec<u8>> {
    let mut k = c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut out = k.stdout.take()?;
    let read = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = out.read_to_end(&mut b);
        b
    });
    let t = Instant::now();
    while matches!(k.try_wait(), Ok(None)) {
        if t.elapsed().as_secs() >= secs {
            let _ = k.kill();
            let _ = k.wait();
            return None;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    read.join().ok()
}

/// Один кадр в PNG: для форматов фото, которых нет в Windows (PSD, TGA, EXR...).
pub fn still(path: &Path) -> Option<Vec<u8>> {
    let mut c = Command::new(tool("ffmpeg.exe")?);
    c.args(["-v", "error", "-nostdin", "-i"]).arg(path).args(["-frames:v", "1", "-c:v", "png", "-compression_level", "1", "-f", "image2pipe", "-"]);
    output(c, 60).filter(|b| !b.is_empty())
}

/// Достаёт вложенные шрифты в папку dir. Имена даём свои: в файле может быть любой путь.
pub fn fonts(path: &Path, list: &[(usize, u64)], dir: &Path, job: &Job) -> Vec<PathBuf> {
    let Some(exe) = tool("ffmpeg.exe") else { return vec![] };
    // Всему есть предел: огромные вложения бывают в испорченных файлах.
    let mut room = FONT_ROOM;
    let list: Vec<usize> = list.iter().filter(|f| f.1 <= room && { room -= f.1; true }).map(|f| f.0).take(150).collect();
    if std::fs::create_dir_all(dir).is_err() {
        return vec![];
    }
    let mut c = Command::new(exe);
    c.args(["-v", "error", "-nostdin", "-y"]);
    let files: Vec<PathBuf> = list.iter().map(|n| dir.join(format!("{n}.font"))).collect();
    for (n, f) in list.iter().zip(&files) {
        c.arg(format!("-dump_attachment:t:{n}")).arg(f);
    }
    // Без выходного файла ffmpeg вернёт ошибку, но вложения уже сохранит.
    c.arg("-i").arg(path).creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if job.run(c).is_none() || job.wait() {
        let _ = std::fs::remove_dir_all(dir);
        return vec![];
    }
    files.into_iter().filter(|f| f.is_file()).collect()
}

/// Сжатие яркости HDR для отдельных кадров.
const TO_SDR: &str = ",zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=mobius:desat=0,zscale=t=bt709:m=bt709:r=tv";

/// Сохраняет в полном размере первый кадр не раньше at.
pub fn save_frame(path: &Path, at: f64, out: &Path, hdr: bool) -> bool {
    let Some(exe) = tool("ffmpeg.exe") else { return false };
    let vf = format!("scale=trunc(iw*sar/2)*2:ih,setsar=1{}", if hdr { TO_SDR } else { "" });
    let mut c = Command::new(exe);
    c.args(["-v", "error", "-nostdin", "-n"]);
    if at > 0.0 {
        c.args(["-ss", &format!("{at:.4}")]);
    }
    c.arg("-i").arg(path).args(["-map", "0:V:0", "-frames:v", "1", "-vf", &vf, "-c:v", "png"]).arg(out);
    // В простых сборках ffmpeg нет нужного фильтра: тогда сохраняем как есть.
    output(c, 60).is_some() && (out.is_file() || hdr && save_frame(path, at, out, false))
}

/// Вырезает кусок [a, b] без перекодирования в файл рядом с видео. Начаться он может только
/// с ключевого кадра: второе число говорит, на сколько секунд раньше вышло начало.
pub fn cut(path: &Path, a: f64, b: f64) -> Option<(PathBuf, f64)> {
    let mut c = Command::new(tool("ffprobe.exe")?);
    c.args(["-v", "error", "-select_streams", "V:0", "-show_entries", "packet=pts_time,flags", "-of", "csv=p=0", "-read_intervals", &format!("{a:.3}%+#1")]).arg(path);
    let text = String::from_utf8_lossy(&output(c, 60)?).into_owned();
    let key = text.lines().find_map(|l| l.split(',').next()?.trim().parse::<f64>().ok());
    let early = key.map_or(0.0, |k| (a - k).max(0.0));
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let own = matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm" | "ts" | "m2ts" | "mts" | "avi" | "mp3" | "flac" | "m4a" | "m4b" | "ogg" | "opus" | "wav" | "mka");
    let time = |t: f64| crate::files::time(t).replace(':', "-");
    let name = format!("{} {}–{}", path.file_stem()?.to_string_lossy(), time(a), time(b));
    // Не вышло со всеми дорожками или в том же виде файла: пробуем проще и в MKV, он берёт почти всё.
    let tries: &[(&str, bool)] = if own { &[(&ext, true), (&ext, false), ("mkv", false)] } else { &[("mkv", true), ("mkv", false)] };
    for (ext, all) in tries {
        let out = crate::files::free(path.parent()?, &name, ext)?;
        let mut c = Command::new(tool("ffmpeg.exe")?);
        c.args(["-v", "error", "-nostdin", "-n"]);
        if a > 0.0 {
            c.args(["-ss", &format!("{a:.3}")]);
        }
        c.arg("-i").arg(path).args(["-t", &format!("{:.3}", b - a), "-map", "0:V?", "-map", "0:a?"]);
        if *all {
            c.args(["-map", "0:s?"]);
        }
        c.args(["-c", "copy", "-avoid_negative_ts", "make_zero"]).arg(&out);
        if output(c, 3600).is_some() && std::fs::metadata(&out).is_ok_and(|m| m.len() > 1000) {
            return Some((out, early));
        }
        let _ = std::fs::remove_file(&out);
    }
    None
}

/// Маленький кадр BGRA для полосы времени. exact: ровно в этом месте, иначе ближайший
/// ключевой перед ним: его не надо собирать из соседних, и это в разы быстрее.
pub fn preview(path: &Path, at: f64, (w, h): (u32, u32), exact: bool, hdr: bool, job: &Job) -> Option<Vec<u8>> {
    let grab = |pre: &[&str], hdr: bool| {
        let mut c = Command::new(tool("ffmpeg.exe")?);
        c.args(["-v", "error", "-nostdin"]).args(pre);
        if at > 0.0 {
            c.args(["-ss", &format!("{at:.3}")]);
        }
        // Без setpts кадр раньше места перемотки ffmpeg выбросит.
        let mut vf = format!("setpts=N,scale={w}:{h}:flags=area");
        if hdr {
            vf += TO_SDR;
        }
        c.arg("-i").arg(path).args(["-map", "0:V:0", "-an", "-sn", "-frames:v", "1", "-vf", &vf, "-pix_fmt", "bgra", "-f", "rawvideo", "-"]);
        // Приоритет ниже обычного: видео важнее.
        c.creation_flags(NO_WINDOW | 0x4000).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut out = job.run(c)??;
        let mut b = vec![];
        let _ = out.read_to_end(&mut b);
        (!job.wait() && b.len() == w as usize * h as usize * 4).then_some(b)
    };
    let first: &[&str] = if exact { &["-threads", "2"] } else { &["-threads", "1", "-noaccurate_seek", "-skip_frame", "nokey"] };
    // Второй раз проще: в конце файла кадра может не быть, а в сборке ffmpeg нужного фильтра.
    grab(first, hdr).or_else(|| grab(&["-threads", "1", "-noaccurate_seek"], false))
}

/// Чтение субтитров через ffmpeg; для вшитых он проходит весь файл, поэтому умеет прерываться.
#[derive(Clone, Default)]
pub struct Job(Arc<Mutex<(bool, Option<Child>)>>);
impl Job {
    /// Запускает программу, если задачу ещё не отменили; отдаёт её вывод.
    fn run(&self, mut c: Command) -> Option<Option<std::process::ChildStdout>> {
        let mut g = self.0.lock().unwrap();
        if g.0 {
            return None;
        }
        let mut k = c.spawn().ok()?;
        let out = k.stdout.take();
        g.1 = Some(k);
        Some(out)
    }

    /// Ждёт завершения; true, если задачу отменили.
    fn wait(&self) -> bool {
        loop {
            let mut g = self.0.lock().unwrap();
            if !g.1.as_mut().is_some_and(|k| matches!(k.try_wait(), Ok(None))) {
                g.1 = None;
                return g.0;
            }
            // Замок держим недолго: иначе отмена из окна ждала бы вместе с нами.
            drop(g);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn stop(&self) {
        self.cancel();
    }

    pub fn cancel(&self) {
        let mut g = self.0.lock().unwrap();
        g.0 = true;
        if let Some(mut k) = g.1.take() {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
}

/// Готовые реплики отдаёт в `more` по ходу чтения: большой фильм читается долго.
/// Больше этого из одного файла не читаем: столько субтитров и шрифтов в жизни не бывает.
pub const SUB_ROOM: u64 = 64 << 20;
const FONT_ROOM: u64 = 128 << 20;

pub fn subtitles(path: &Path, n: usize, ass: bool, job: &Job, mut more: impl FnMut(&str)) -> Option<String> {
    let mut c = Command::new(tool("ffmpeg.exe")?);
    c.args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map", &format!("0:s:{n}"), "-flush_packets", "1"])
        // ASS забираем как есть, со стилями; остальное переводим в SRT.
        .args(if ass { &["-c:s", "copy", "-f", "ass", "-"][..] } else { &["-f", "srt", "-"] })
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut out = job.run(c)??;
    let (mut b, mut part, mut last, mut pause) = (vec![], [0u8; 16384], Instant::now(), Duration::from_secs(1));
    while let Ok(n) = out.read(&mut part)
        && n > 0
    {
        b.extend_from_slice(&part[..n]);
        if b.len() as u64 > SUB_ROOM {
            job.cancel();
            break;
        }
        if last.elapsed() > pause && b.ends_with(if ass { b"\n" } else { b"\n\n" }) {
            let t = Instant::now();
            more(&crate::subs::decode(&b));
            last = Instant::now();
            // Каждый раз разбираем всё с начала, поэтому чем это дольше, тем реже.
            pause = (last - t).mul_f32(20.0).max(Duration::from_secs(1));
        }
    }
    job.wait();
    (!b.is_empty()).then(|| crate::subs::decode(&b))
}

/// Субтитры-картинки: дорожка n или весь файл .sup, .idx. Отдаёт их в `first`, как только появится первая.
pub fn pictures(path: &Path, n: usize, copy: bool, job: &Job, first: impl FnOnce(Pics)) -> Option<Pics> {
    let mut c = Command::new(tool("ffmpeg.exe")?);
    c.args(["-v", "error", "-nostdin", "-i"]).arg(path).args(["-map", &format!("0:s:{n}"), "-c:s"]);
    // Редкие виды картинок ffmpeg переводит в вид DVD.
    c.arg(if copy { "copy" } else { "dvdsub" });
    c.args(["-cluster_time_limit", "1000", "-flush_packets", "1", "-f", "matroska", "-"]);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let out = job.run(c)??;
    let p = Pics::read(std::io::BufReader::with_capacity(1 << 16, out), first);
    if p.is_none() {
        job.cancel();
    }
    job.wait();
    p
}

/// Полезная часть кадра в долях 0..1: x, y, ширина, высота.
pub type Area = (f32, f32, f32, f32);
pub const WHOLE: Area = (0.0, 0.0, 1.0, 1.0);

const LOOK: (usize, usize) = (640, 540);

/// Ищет чёрные полосы, вшитые в само видео: смотрит пять кадров из разных мест
/// и берёт общую область, чтобы тёмная сцена не сошла за полосу.
pub fn bars(path: &Path, duration: f64) -> Area {
    let Some(exe) = tool("ffmpeg.exe") else { return WHOLE };
    let grab = |k: f64| {
        let mut c = Command::new(&exe);
        c.args(["-v", "error", "-nostdin"]);
        if duration > 0.0 {
            c.args(["-ss", &format!("{:.3}", duration * k)]);
        }
        c.arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("scale={}:{}:flags=area", LOOK.0, LOOK.1), "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
        lit_box(&output(c, 60)?)
    };
    let boxes: Vec<_> = std::thread::scope(|s| {
        let t: Vec<_> = [0.1, 0.3, 0.5, 0.7, 0.9].map(|k| s.spawn(move || grab(k))).into_iter().collect();
        t.into_iter().filter_map(|t| t.join().ok()?).collect()
    });
    area(&boxes)
}

/// Границы нечёрной части кадра (включительно); None: кадр чёрный или не прочитан.
fn lit_box(px: &[u8]) -> Option<[usize; 4]> {
    let (w, h) = LOOK;
    if px.len() < w * h {
        return None;
    }
    // Шум сжатия и редкие точки на полосе не считаем картинкой.
    let lit = |x: usize, y: usize| px[y * w + x] > 36;
    let row = |y: &usize| (0..w).filter(|x| lit(*x, *y)).count() > w / 100;
    let col = |x: &usize| (0..h).filter(|y| lit(*x, *y)).count() > h / 100;
    Some([(0..w).find(col)?, (0..h).find(row)?, (0..w).rev().find(col)?, (0..h).rev().find(row)?])
}

fn area(boxes: &[[usize; 4]]) -> Area {
    let Some(b) = boxes.iter().copied().reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else { return WHOLE };
    // Полоса тоньше 1 % это просто край кадра; у настоящей срезаем ещё точку размытой границы.
    let side = |lo: usize, hi: usize, n: usize| {
        let cut = |v: usize| if v * 100 > n { v + 1 } else { 0 };
        let (a, b) = (cut(lo), cut(n - 1 - hi));
        (a as f32 / n as f32, n.saturating_sub(a + b) as f32 / n as f32)
    };
    let ((x, w), (y, h)) = (side(b[0], b[2], LOOK.0), side(b[1], b[3], LOOK.1));
    // Слишком мало картинки: скорее всего, тёмный фильм, а не полосы.
    if w < 0.3 || h < 0.3 { WHOLE } else { (x, y, w, h) }
}

/// Часы видео, под которые подстраивается звук из отдельного файла.
pub type Lead = Arc<Mutex<Clock>>;

pub struct Clock {
    t: f64,
    at: Instant,
    run: bool,
    rate: f64,
}
impl Clock {
    pub fn lead() -> Lead {
        Arc::new(Mutex::new(Clock { t: 0.0, at: Instant::now(), run: false, rate: 1.0 }))
    }
    pub fn follow(&mut self, t: f64, run: bool, rate: f64) {
        self.set(t, run);
        self.rate = rate;
    }
    pub fn running(&self) -> bool {
        self.run
    }
    pub fn rate(&self) -> f64 {
        self.rate
    }
    pub fn now(&self) -> f64 {
        if self.run { self.t + self.at.elapsed().as_secs_f64() * self.rate } else { self.t }
    }
    pub fn set(&mut self, t: f64, run: bool) {
        (self.t, self.at, self.run) = (t, Instant::now(), run);
    }
}

pub struct Shared {
    pub hwnd: isize,
    pub msg: u32,
    pub id: u32,
    pub stop: AtomicBool,
    pub paused: AtomicBool,
    pub volume: AtomicU32,
    pub clock: Mutex<Clock>,
    pub frame: Mutex<(Vec<u8>, bool)>,
    pub alive: AtomicU32,
    /// Время показанного кадра (биты f64): часы звука могут его обгонять.
    pub shown: AtomicU64,
    /// Видео ещё не показало первый кадр: звук ждёт.
    pub hold: AtomicBool,
    /// Звук уже пошёл.
    pub sound: AtomicBool,
    /// Окно свёрнуто, картинку не готовим.
    pub hidden: AtomicBool,
    /// Длина файла в секундах (биты f64), если известна.
    pub len: AtomicU64,
    /// Это свой движок: события называем так же, как IMFMediaEngine.
    pub mf: AtomicBool,
}

/// Следующий трек, уже готовый играть: звук перейдёт на него, не останавливаясь.
pub struct Follow {
    pub s: Arc<Shared>,
    pub out: Box<dyn Read + Send>,
    pub hz: u32,
}
pub type Queue = Arc<Mutex<Option<Follow>>>;

pub const EV_FRAME: usize = 1;
pub const EV_END: usize = 2;
/// Звуковое устройство сменилось: продолжить с того же места на новом.
pub const EV_SOUND: usize = 3;
/// Кадры не успевают.
pub const EV_SLOW: usize = 4;
/// Музыка скоро кончится: пора готовить следующий трек.
pub const EV_SOON: usize = 5;
/// Монопольно занять устройство не вышло.
pub const EV_BUSY: usize = 6;

impl Shared {
    /// alive: сколько потоков играют; hold: звук ждёт первого кадра.
    pub fn new(hwnd: isize, msg: u32, id: u32, at: f64, rate: f64, volume: f32, paused: bool, alive: u32, hold: bool) -> Shared {
        Shared {
            hwnd,
            msg,
            id,
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(paused),
            volume: AtomicU32::new(volume.to_bits()),
            clock: Mutex::new(Clock { t: at, at: Instant::now(), run: false, rate }),
            frame: Mutex::new((Vec::new(), false)),
            alive: AtomicU32::new(alive),
            shown: AtomicU64::new(at.to_bits()),
            hold: AtomicBool::new(hold),
            sound: AtomicBool::new(false),
            hidden: AtomicBool::new(false),
            len: AtomicU64::new(0),
            mf: AtomicBool::new(false),
        }
    }
    /// Звука нет или он уже кончился.
    pub fn alone(&self) -> bool {
        self.alive.load(Relaxed) < 2
    }

    /// Играть больше нечему.
    pub fn over(&self) -> bool {
        self.alive.load(Relaxed) <= self.hidden.load(Relaxed) as u32
    }

    fn post(&self, ev: usize) {
        let ev = match ev {
            _ if !self.mf.load(Relaxed) => ev,
            EV_END => windows::Win32::Media::MediaFoundation::MF_MEDIA_ENGINE_EVENT_ENDED.0 as usize,
            EV_SOON | EV_BUSY => 9000 + ev,
            _ => crate::own::EV_SOUND as usize,
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(((self.id as usize) << 32) | ev), LPARAM(0));
        }
    }
    /// Ждёт, пока появится другое звуковое устройство или освободится прежнее; false, если ждать больше незачем.
    pub fn new_device(&self, bad: &Option<String>) -> bool {
        let mut tries = 0;
        while !self.stop.load(Relaxed) && self.alive.load(Relaxed) > 1 {
            std::thread::sleep(Duration::from_millis(500));
            tries += 1;
            let now = sound::target_id();
            if now.is_some() && (now != *bad || tries % 8 == 0 && now.as_deref().is_some_and(sound::free)) {
                return true;
            }
            // Картинки нет, звука тоже: файл всё равно должен закончиться.
            let len = f64::from_bits(self.len.load(Relaxed));
            if len > 0.0 && self.hidden.load(Relaxed) && self.clock.lock().unwrap().now() >= len {
                break;
            }
        }
        false
    }

    pub fn done(&self) {
        let left = self.alive.fetch_sub(1, Relaxed) - 1;
        if left <= self.hidden.load(Relaxed) as u32 && !self.stop.load(Relaxed) {
            let mut c = self.clock.lock().unwrap();
            let t = c.now();
            c.set(t, false);
            self.post(EV_END);
        }
    }
}

/// Процесс, который готовит картинку. over: он закончил или больше не нужен.
struct Film {
    kid: Child,
    over: Arc<AtomicBool>,
}
impl Drop for Film {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
        let _ = self.kid.kill();
        let _ = self.kid.wait();
    }
}

struct Run {
    s: Arc<Shared>,
    film: Option<Film>,
    sound: Option<Child>,
}
impl Drop for Run {
    fn drop(&mut self) {
        self.s.stop.store(true, Relaxed);
        if let Some(k) = &mut self.sound {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
}

/// ffmpeg, который читает file с места at и пишет в канал.
fn reader(exe: &Path, pre: &[&str], at: f64, file: &Path) -> Command {
    let mut c = Command::new(exe);
    c.args(["-v", "error", "-nostdin"]).args(pre);
    // Перемотка на ноль ломает FLV и WebP.
    if at > 0.0 {
        c.args(["-ss", &format!("{at:.3}")]);
    }
    c.arg("-i").arg(file);
    c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    c
}

pub struct Ff {
    pub id: u32,
    pub info: Info,
    path: PathBuf,
    target: (isize, u32),
    run: Option<Run>,
    paused: bool,
    volume: f32,
    rate: f64,
    /// Номер звуковой дорожки.
    track: usize,
    /// Сдвиг звука в секундах; больше нуля: звук позже.
    delay: f64,
    pub ended: bool,
    /// Звук берём из этого файла, а не из path.
    sound: Option<PathBuf>,
    /// Декодировать видеокартой, даже если файл не тяжёлый.
    push: bool,
    /// Играем только звук, а видео показывает Media Foundation.
    lead: Option<Lead>,
    back: std::cell::Cell<(f64, f64)>,
    /// Сюда кладут следующий трек, чтобы между ними не было паузы.
    next: Queue,
}

impl Ff {
    pub fn open(hwnd: HWND, msg: u32, id: u32, path: &Path, info: Info, volume: f32, rate: f64, track: usize, sound: Option<PathBuf>, delay: f64, at: f64) -> Ff {
        let mut f = Ff { sound, push: false, lead: None, back: Default::default(), next: Queue::default(), id, info, path: path.into(), target: (hwnd.0 as isize, msg), run: None, paused: false, volume, rate, track, delay, ended: false };
        f.start(at);
        f
    }

    /// Один звук из отдельного файла; место и паузу задают часы видео.
    pub fn sound(hwnd: HWND, msg: u32, id: u32, file: &Path, volume: f32, rate: f64, delay: f64, lead: Lead, at: f64) -> Ff {
        let info = Info { audio: true, ..Info::default() };
        let mut f = Ff { id, info, path: file.into(), target: (hwnd.0 as isize, msg), run: None, paused: false, volume, rate, track: 0, delay, ended: false, sound: None, push: false, lead: Some(lead), back: Default::default(), next: Queue::default() };
        f.start(at);
        f
    }
    /// Музыка, которая начнётся сама, как только кончится эта.
    pub fn follow(&self, id: u32, path: &Path, info: Info) -> Option<Ff> {
        let mut f = Ff { id, info, path: path.into(), run: None, sound: None, push: false, lead: None, back: Default::default(), next: self.next.clone(), track: 0, delay: 0.0, ended: false, paused: false, ..*self };
        let s = Arc::new(Shared::new(self.target.0, self.target.1, id, 0.0, self.rate, self.volume, false, 1, false));
        s.len.store(f.info.duration.to_bits(), Relaxed);
        let mut k = f.voice(&tool("ffmpeg.exe")?, 0.0).spawn().ok()?;
        let out = k.stdout.take()?;
        *self.next.lock().unwrap() = Some(Follow { s: s.clone(), out: Box::new(out), hz: RATE });
        f.run = Some(Run { s, film: None, sound: Some(k) });
        Some(f)
    }
    /// Звук уже перешёл на этот трек.
    pub fn going(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.s.sound.load(Relaxed))
    }

    pub fn paused(&self) -> bool {
        self.paused
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Меняет настройки звука; действуют со следующего seek.
    pub fn tune(&mut self, rate: f64, delay: f64) {
        (self.rate, self.delay) = (rate, delay);
    }

    /// Запускает картинку с места at.
    fn film(&self, exe: &Path, s: &Arc<Shared>, at: f64) -> Option<Film> {
        // Аппаратный декодер стартует почти секунду, поэтому только для тяжёлого.
        let hw = self.hardware();
        let mut pre = vec!["-hide_banner", "-nostats", "-v", "info"];
        if hw {
            pre.extend(["-hwaccel", "d3d11va"]);
        }
        let mut c = reader(exe, &pre, at, &self.path);
        let i = &self.info;
        let m = if i.hdr { "bt2020" } else if i.hd { "bt709" } else { "bt601" };
        let mut vf = vec![];
        if i.deint {
            vf.push(format!("bwdif=send_field:auto:{}", if i.fields { "all" } else { "interlaced" }));
        }
        // Кадры показываем в их собственное время; частоту меняем, только если экрану или процессору она велика.
        let full = i.full_fps * (1 + i.deint as u32) as f64;
        let own = keeps_times();
        if !own || i.fps < full * 0.99 {
            vf.push(format!("fps={}", i.fps));
        }
        if !(i.yuv && i.plain && (i.w, i.h) == i.full) {
            let mut s = format!("scale={}:{}:flags=bilinear", i.w, i.h);
            if i.guess {
                s += &format!(":in_color_matrix={m}");
            }
            if i.yuv {
                s += &format!(":out_color_matrix={m}:out_range=tv");
            }
            vf.push(s);
        }
        if own {
            vf.push("showinfo=checksum=0".into());
            // Время кадров он пишет туда же, куда ошибки.
            c.args(["-fps_mode", "passthrough"]).stderr(Stdio::piped());
        }
        let vf = vf.join(",");
        // V (не v) пропускает обложки альбомов.
        c.args(["-map", "0:V:0", "-an", "-sn", "-vf", if vf.is_empty() { "null" } else { &vf }, "-pix_fmt", if i.yuv && i.hdr { "p010le" } else if i.yuv { "nv12" } else { "bgra" }, "-f", "rawvideo", "-"]);
        let mut kid = c.spawn().ok()?;
        let out = kid.stdout.take()?;
        let (tx, times) = std::sync::mpsc::channel();
        if let Some(e) = kid.stderr.take() {
            std::thread::spawn(move || {
                use std::io::BufRead;
                let mut l = vec![];
                let mut e = std::io::BufReader::with_capacity(4096, e);
                while e.read_until(b'\n', &mut l).is_ok_and(|n| n > 0) {
                    if let Some(t) = l.windows(9).any(|w| w == b"pts_time:").then(|| stamp(&String::from_utf8_lossy(&l))) {
                        let _ = tx.send(t);
                    }
                    l.clear();
                }
            });
        }
        let over = Arc::new(AtomicBool::new(false));
        let (s, i, o) = (s.clone(), self.info.clone(), over.clone());
        std::thread::spawn(move || {
            video(&s, &o, out, &i, at, times);
            // Картинку убрали нарочно: файл ещё играет.
            if !o.swap(true, Relaxed) {
                s.hold.store(false, Relaxed);
                s.done();
            }
        });
        Some(Film { kid, over })
    }

    /// Окно свёрнуто: картинку не готовим, играет только звук. on: снова нужна.
    pub fn show(&mut self, on: bool) {
        let at = self.pos();
        let Some(r) = &self.run else { return };
        let s = r.s.clone();
        // Конец файла без картинки узнаём по звуку, поэтому он должен уже идти.
        if self.ended || s.alive.load(Relaxed) < 2 || !s.sound.load(Relaxed) {
            return;
        }
        let film = if on {
            if !s.hidden.swap(false, Relaxed) {
                return;
            }
            // Пока ffmpeg запустится, звук уйдёт вперёд.
            let at = if self.paused { at } else { at + 0.3 * self.rate };
            let f = tool("ffmpeg.exe").and_then(|exe| self.film(&exe, &s, at));
            if f.is_none() {
                s.hidden.store(true, Relaxed);
            }
            f
        } else {
            if r.film.as_ref().is_none_or(|f| f.over.swap(true, Relaxed)) {
                return;
            }
            s.hidden.store(true, Relaxed);
            None
        };
        if let Some(r) = &mut self.run {
            r.film = film;
        }
    }

    fn start(&mut self, at: f64) {
        self.run = None;
        self.ended = false;
        let Some(exe) = tool("ffmpeg.exe") else { return };
        let with_audio = self.info.audio || self.sound.is_some();
        let s = Arc::new(Shared::new(
            self.target.0,
            self.target.1,
            self.id,
            at,
            self.rate,
            self.volume,
            self.paused,
            self.info.video as u32 + with_audio as u32,
            self.info.video,
        ));
        let mut run = Run { s: s.clone(), film: None, sound: None };
        if self.info.video {
            run.film = self.film(&exe, &s, at);
            if run.film.is_none() {
                s.hold.store(false, Relaxed);
                s.done();
            }
        }
        if with_audio {
            let film = self.info.video || self.lead.is_some();
            s.len.store(self.info.duration.to_bits(), Relaxed);
            self.next = Queue::default();
            let next = (!film).then(|| self.next.clone());
            match self.voice(&exe, at).spawn() {
                Ok(mut k) => {
                    let out = k.stdout.take().unwrap();
                    run.sound = Some(k);
                    let (s, rate, lead) = (s.clone(), self.rate, self.lead.clone());
                    std::thread::spawn(move || voice(s, out, at, rate, RATE, lead, next));
                }
                Err(_) => s.done(),
            }
        }
        self.run = Some(run);
    }

    /// ffmpeg, который отдаёт звук с места at.
    fn voice(&self, exe: &Path, at: f64) -> Command {
        {
            // Сдвиг: читаем звук с другого места, а чего нет до начала файла, дополняем тишиной.
            let from = at - self.delay;
            let mut c = reader(exe, &[], from.max(0.0), self.sound.as_ref().unwrap_or(&self.path));
            c.args(["-map", &format!("0:a:{}", if self.sound.is_some() { 0 } else { self.track }), "-vn", "-sn"]);
            let mut af = vec![];
            if from < 0.0 {
                af.push(format!("adelay={:.0}:all=1", -from * 1000.0));
            }
            if self.rate != 1.0 {
                af.push(format!("atempo={}", self.rate));
            }
            // Как громко в стерео слышны центр и задние каналы.
            let (center, side) = crate::fx::mix();
            af.push(format!("aresample=clev={center:.3}:slev={side:.3},aformat=channel_layouts=stereo"));
            c.args(["-af", &af.join(","), "-ac", "2", "-ar", "48000", "-f", "f32le", "-"]);
            c
        }
    }

    pub fn play(&mut self) {
        self.paused = false;
        if self.ended {
            self.start(0.0);
        } else if let Some(r) = &self.run {
            r.s.paused.store(false, Relaxed);
            // При наличии звука часы запустит звуковой поток.
            let mut c = r.s.clock.lock().unwrap();
            let t = c.now();
            c.set(t, !r.s.hold.load(Relaxed));
        }
    }
    pub fn pause(&mut self) {
        self.paused = true;
        if let Some(r) = &self.run {
            r.s.paused.store(true, Relaxed);
            let mut c = r.s.clock.lock().unwrap();
            let t = c.now();
            c.set(t, false);
        }
    }
    pub fn pos(&self) -> f64 {
        let t = self.run.as_ref().map_or(0.0, |r| r.s.clock.lock().unwrap().now());
        if self.info.duration > 0.0 { t.min(self.info.duration) } else { t }
    }
    /// Время чуть раньше кадра, который на экране (d = 0), или соседнего.
    /// ffmpeg начинает с первого кадра не раньше указанного времени.
    pub fn frame_at(&self, d: f64) -> f64 {
        let t = self.run.as_ref().map_or(0.0, |r| f64::from_bits(r.s.shown.load(Relaxed)));
        let mut d = d - 0.3;
        if d < -1.0 {
            // Кадр держится дольше обычного, и прошлый шаг назад попал в него же: отступаем дальше.
            let (at, k) = self.back.get();
            let k = if (at - t).abs() < 0.002 { k + 1.0 } else { 0.0 };
            self.back.set((t, k));
            d -= k;
        }
        (t + d / self.info.fps * if self.info.deint { 2.0 } else { 1.0 }).max(0.0)
    }
    /// Шагали назад, а пришёл тот же кадр: он держится дольше обычного, и шагнуть надо ещё раз.
    pub fn missed(&self) -> bool {
        let t = self.run.as_ref().map_or(0.0, |r| f64::from_bits(r.s.shown.load(Relaxed)));
        let (at, k) = self.back.get();
        let same = at > 0.0 && (at - t).abs() < 0.002 && k < 9.0;
        if !same {
            self.back.set((0.0, 0.0));
        }
        same
    }
    /// Помогает ли ffmpeg видеокарта; false значит, что точно нет.
    pub fn hardware(&self) -> bool {
        let i = &self.info;
        self.can_hardware() && (self.push || i.big || i.rate(i.full.0, i.full.1, i.full_fps) > 1920.0 * 1080.0 * 61.0)
    }
    fn can_hardware(&self) -> bool {
        matches!(self.info.codec.as_str(), "h264" | "hevc" | "vp9" | "av1")
    }
    /// Процессор не успевает: пробуем видеокарту. false: она уже работает или не умеет.
    pub fn speed_up(&mut self) -> bool {
        let new = self.can_hardware() && !self.hardware();
        self.push |= new;
        new
    }
    /// Другой размер или частота вывода с того же места.
    pub fn change(&mut self, i: Info) {
        self.info = i;
        if !self.ended {
            self.start(self.pos());
        }
    }
    pub fn seek(&mut self, t: f64) {
        self.start(t.max(0.0));
    }
    /// Запущенные ffmpeg.
    pub fn processes(&self) -> impl Iterator<Item = HANDLE> {
        use std::os::windows::io::AsRawHandle;
        self.run.iter().flat_map(|r| r.film.iter().map(|f| &f.kid).chain(&r.sound)).map(|k| HANDLE(k.as_raw_handle()))
    }
    pub fn set_delay(&mut self, d: f64) {
        self.delay = d;
        if !self.ended {
            self.start(self.pos());
        }
    }
    pub fn set_track(&mut self, n: usize, sound: Option<PathBuf>) {
        (self.track, self.sound) = (n, sound);
        self.start(self.pos());
    }
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v;
        if let Some(r) = &self.run {
            r.s.volume.store(v.to_bits(), Relaxed);
        }
    }
    pub fn set_rate(&mut self, r: f64) {
        self.rate = r;
        if !self.ended {
            self.start(self.pos());
        }
    }
    /// Забирает новый кадр BGRA, если он есть.
    pub fn with_frame(&self, f: impl FnOnce(&[u8])) {
        if let Some(r) = &self.run {
            let mut g = r.s.frame.lock().unwrap();
            if g.1 {
                g.1 = false;
                f(&g.0);
            }
        }
    }
}

fn video(s: &Shared, over: &AtomicBool, mut out: impl Read, i: &Info, start: f64, times: std::sync::mpsc::Receiver<Option<f64>>) {
    let mut last = start - 1.0;
    let mut buf = vec![0u8; i.bytes()];
    let mut n = 0u64;
    // Сколько кадров пришло и пропущено за последние секунды; первые не считаем: идёт разгон.
    let (mut seen, mut lost, mut since, mut told) = (0, 0, Instant::now() + Duration::from_secs(1), false);
    let stop = || s.stop.load(Relaxed) || over.load(Relaxed);
    while !stop() && out.read_exact(&mut buf).is_ok() {
        // Строка о кадре приходит раньше его самого.
        let stamp = times.recv_timeout(Duration::from_millis(500)).ok().flatten().map(|t| start + t);
        let pts = stamp.filter(|t| *t > last && *t < last + 3600.0).unwrap_or(if n == 0 { start } else { last + 1.0 / i.fps });
        last = pts;
        if n == 0 && !i.audio {
            let run = !s.paused.load(Relaxed);
            s.clock.lock().unwrap().set(start, run);
        }
        let mut late = 0.0;
        // Первый кадр показываем сразу, остальные по часам.
        let first = n == 0;
        loop {
            if first {
                break;
            }
            if stop() {
                return;
            }
            let (d, run, rate) = {
                let c = s.clock.lock().unwrap();
                (pts - c.now(), c.run, c.rate)
            };
            if !run {
                (seen, lost, since) = (0, 0, Instant::now() + Duration::from_secs(1));
                std::thread::sleep(Duration::from_millis(20));
            } else if d > 0.001 {
                std::thread::sleep(Duration::from_secs_f64((d / rate).min(0.05)));
            } else {
                late = -d;
                break;
            }
        }
        n += 1;
        // Опоздание до 0,08 с незаметно, а пропуски видны.
        if late < (3.0 / i.fps).max(0.08) || n.is_multiple_of(8) {
            let mut g = s.frame.lock().unwrap();
            std::mem::swap(&mut g.0, &mut buf);
            s.shown.store(pts.to_bits(), Relaxed);
            g.1 = true;
            drop(g);
            buf.resize(i.bytes(), 0);
            s.post(EV_FRAME);
            s.hold.store(false, Relaxed);
        } else {
            lost += 1;
        }
        seen += 1;
        if since.elapsed() > Duration::from_secs(4) {
            if lost * 3 > seen && !told {
                told = true;
                s.post(EV_SLOW);
            }
            (seen, lost, since) = (0, 0, Instant::now());
        }
    }
}

/// Поток звука: от начала до конца файла, перемотки или смены устройства.
/// hz: частота звука, next: где появится следующий трек.
pub fn voice(mut s: Arc<Shared>, out: impl Read + 'static, at: f64, rate: f64, hz: u32, lead: Option<Lead>, next: Option<Queue>) {
    // Без закрытия COM каждый открытый файл оставлял бы восемь системных событий.
    let _com = crate::own::Com::new();
    let (mut dev, mut began) = (None, false);
    let moved = match audio(&mut s, Box::new(out), at, rate, hz, lead, next, &mut dev, &mut began) {
        Ok(moved) => moved,
        // Наушники отключились на ходу; часы пока идут сами.
        Err(_) if began => true,
        Err(_) => {
            // Нет звукового устройства: видео идёт по системным часам.
            let run = !s.paused.load(Relaxed);
            s.clock.lock().unwrap().set(at, run);
            s.new_device(&dev)
        }
    };
    if !moved {
        s.done();
    } else if !s.stop.load(Relaxed) {
        s.post(EV_SOUND);
    }
}

/// За сколько секунд до конца готовим следующий трек.
const SOON: f64 = 6.0;

/// Играет звук; true, если пора перейти на другое устройство.
/// name: имя нашего устройства, began: звук уже пошёл.
fn audio(s: &mut Arc<Shared>, mut out: Box<dyn Read>, mut start: f64, rate: f64, hz: u32, lead: Option<Lead>, next: Option<Queue>, name: &mut Option<String>, began: &mut bool) -> Result<bool> {
    unsafe {
        // Монопольно устройство занимаем, только пока играем: на паузе оно нужно другим.
        while sound::alone() && s.paused.load(Relaxed) && !s.stop.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(20));
        }
        if s.stop.load(Relaxed) {
            return Ok(false);
        }
        let mut turn = sound::turn();
        let (dev, id) = sound::target()?;
        *name = Some(id.clone());
        let want = sound::alone();
        let grabbed = if want { sound::grab(&dev, hz) } else { None };
        let form = grabbed.as_ref().map(|g| g.1);
        let mut looked = Instant::now();
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // IEEE float
            nChannels: 2,
            nSamplesPerSec: hz,
            nAvgBytesPerSec: hz * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        let cl = match grabbed {
            Some(g) => g.0,
            None => {
                if want && sound::busy() {
                    s.post(EV_BUSY);
                }
                let cl: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
                let ok = cl.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    2_000_000, // 200 мс
                    0,
                    &fmt,
                    None,
                );
                if let Err(e) = ok {
                    // Выбранное вручную устройство не подошло: играем через системное.
                    return if sound::refuse(&id) { Ok(true) } else { Err(e) };
                }
                cl
            }
        };
        let size = cl.GetBufferSize()?;
        let rc: IAudioRenderClient = cl.GetService()?;
        let mut buf = vec![0u8; size as usize * 8];
        // Устройству, занятому целиком, отдаём его собственный вид чисел.
        let mut mine = vec![0f32; if form.is_some() { size as usize * 2 } else { 0 }];
        // Следующий трек уже дописывается: чьи это часы и с какого кадра.
        let mut tail: Option<(Arc<Shared>, u64)> = None;
        let (mut base, mut told, mut rested) = (0u64, next.is_none(), None::<Instant>);
        let mut lim = crate::boost::Limiter::default();
        let mut fx = crate::fx::Fx::default();
        // Звук выше предела уже встречался: дальше его бережёт ограничитель.
        let mut hot = false;
        let (mut written, mut running, mut eof) = (0u64, false, false);
        // Подстройка под часы видео, в кадрах звука: выбросить, добавить тишины, итог.
        let (mut cut, mut quiet, mut moved) = (0i64, 0i64, 0i64);
        let (mut checked, mut off) = (Instant::now(), 0);
        while !s.stop.load(Relaxed) {
            let wait = lead.as_ref().is_some_and(|l| !l.lock().unwrap().run);
            if s.paused.load(Relaxed) || s.hold.load(Relaxed) || wait {
                if running {
                    cl.Stop()?;
                    running = false;
                }
                if form.is_some() && s.paused.load(Relaxed) && rested.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(2) {
                    return Ok(true);
                }
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            rested = None;
            let pad = cl.GetCurrentPadding()?;
            if looked.elapsed() > Duration::from_millis(1500) || turn != sound::turn() {
                (looked, turn) = (Instant::now(), sound::turn());
                sound::forgive();
                let now = sound::target_id();
                if now.is_some() && now != *name || want != sound::alone() {
                    let _ = cl.Stop();
                    return Ok(true);
                }
            }
            // Файл прочитан, а следующий только что подготовлен.
            eof &= tail.is_some() || next.as_ref().is_none_or(|n| n.lock().unwrap().is_none());
            if eof && pad == 0 {
                break;
            }
            let free = size - pad;
            if quiet > 0 && free > 0 {
                let n = quiet.min(free as i64);
                rc.GetBuffer(n as u32)?;
                rc.ReleaseBuffer(n as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
                (written, quiet, moved) = (written + n as u64, quiet - n, moved - n);
            } else if !eof && free >= hz / 50 {
                let want = free as usize * 8;
                let mut got = 0;
                while got < want {
                    match out.read(&mut buf[got..want]) {
                        Ok(0) | Err(_) => {
                            // Дальше без остановки идёт следующий трек, если он готов.
                            let f = if tail.is_none() { next.as_ref().and_then(|n| n.lock().unwrap().take()) } else { None };
                            if let Some(f) = f.filter(|f| f.hz == hz) {
                                out = f.out;
                                tail = Some((f.s, written + (got / 8) as u64));
                                continue;
                            }
                            eof = true;
                            break;
                        }
                        Ok(k) => got += k,
                    }
                }
                if let Some(l) = lead.as_ref().filter(|_| written == 0 && moved == 0 && got > 0) {
                    // Пока ffmpeg запускался, видео ушло вперёд: догоняем до первого звука.
                    cut = (((l.lock().unwrap().now() - start) / rate * hz as f64) as i64).max(0);
                }
                let skip = cut.min((got / 8) as i64);
                (cut, moved) = (cut - skip, moved + skip);
                let frames = (got / 8) as u32 - skip as u32;
                if frames == 0 && !eof {
                    continue;
                }
                if frames > 0 {
                    let v = f32::from_bits(s.volume.load(Relaxed));
                    let to = rc.GetBuffer(frames)?;
                    let dst = match form {
                        Some(_) => &mut mine[..frames as usize * 2],
                        None => std::slice::from_raw_parts_mut(to as *mut f32, frames as usize * 2),
                    };
                    for (d, b) in dst.iter_mut().zip(buf[skip as usize * 8..].chunks_exact(4)) {
                        *d = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                    }
                    if fx.ready(2, hz) {
                        fx.run(dst);
                    }
                    hot |= v > 1.0 || dst.iter().any(|x| x.abs() * v > 1.0);
                    if hot {
                        dst.chunks_exact_mut(2).for_each(|c| lim.run(c, v, hz));
                    } else {
                        dst.iter_mut().for_each(|x| *x *= v);
                    }
                    if let Some(form) = form {
                        form.put(dst, std::slice::from_raw_parts_mut(to, dst.len() * form.size()));
                    }
                    rc.ReleaseBuffer(frames, 0)?;
                    written += frames as u64;
                }
            }
            if !running {
                cl.Start()?;
                running = true;
                *began = true;
                s.sound.store(true, Relaxed);
            }
            let played = written.saturating_sub(cl.GetCurrentPadding()? as u64);
            if let Some((n, at)) = tail.take_if(|t| played >= t.1) {
                // Прежний трек доиграл: дальше ведём часы следующего.
                n.sound.store(true, Relaxed);
                s.done();
                (*s, start, base, told) = (n, 0.0, at, false);
            }
            let place = start + ((played - base) as i64 + moved) as f64 / hz as f64 * rate;
            let len = f64::from_bits(s.len.load(Relaxed));
            if !told && len > 0.0 && len - place < SOON * rate {
                told = true;
                s.post(EV_SOON);
            }
            if let Some(l) = lead.as_ref().filter(|_| checked.elapsed() > Duration::from_millis(300) && cut == 0 && quiet == 0) {
                checked = Instant::now();
                let l = l.lock().unwrap();
                let gap = (l.now() - place) / rate;
                // Одиночный скачок часов ещё не повод трогать звук.
                off = if l.run && gap.abs() > 0.05 { off + 1 } else { 0 };
                if off >= 3 {
                    off = 0;
                    let n = (gap * hz as f64) as i64;
                    (cut, quiet) = (n.max(0), (-n).max(0));
                }
            }
            let mut c = s.clock.lock().unwrap();
            // Пауза могла прийти, пока мы ждали данных: тогда часы не трогаем.
            if !s.paused.load(Relaxed) {
                c.set(place, true);
            }
            drop(c);
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = cl.Stop();
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finds_bars() {
        let (w, h) = LOOK;
        let mut px = vec![16u8; w * h];
        assert_eq!(lit_box(&px), None);
        px[70 * w..470 * w].fill(120);
        px[5 * w + 9] = 255; // одинокая точка на полосе
        let b = lit_box(&px).unwrap();
        assert_eq!(b, [0, 70, w - 1, 469]);
        let (x, y, aw, ah) = area(&[b]);
        assert_eq!((x, aw), (0.0, 1.0));
        assert!((y - 71.0 / 540.0).abs() < 1e-5 && (ah - 398.0 / 540.0).abs() < 1e-5);
        assert_eq!(area(&[b, [0, 0, w - 1, h - 1]]), WHOLE);
        assert_eq!(area(&[]), WHOLE);
    }

    #[test]
    fn reads_times() {
        assert_eq!(stamp("[Parsed_showinfo_1 @ 0] n:   3 pts:    100 pts_time:0.1     duration:33"), Some(0.1));
        assert_eq!((stamp("pts_time:NOPTS "), stamp("Stream #0:0")), (None, None));
    }

    #[test]
    fn parses_probe() {
        let s = "[STREAM]\ncodec_name=mjpeg\ncodec_type=video\nwidth=500\nheight=500\nDISPOSITION:attached_pic=1\n[/STREAM]\n\
                 [STREAM]\ncodec_name=hevc\ncodec_type=video\nwidth=3840\nheight=2160\nsample_aspect_ratio=1:1\navg_frame_rate=30000/1001\nDISPOSITION:attached_pic=0\n[SIDE_DATA]\nrotation=-90\n[/SIDE_DATA]\n[/STREAM]\n\
                 [STREAM]\ncodec_name=dts\ncodec_type=audio\navg_frame_rate=0/0\nDISPOSITION:default=1\nTAG:language=rus\nTAG:title=Дубляж\n[/STREAM]\n[STREAM]\ncodec_name=subrip\ncodec_type=subtitle\n[/STREAM]\n[CHAPTER]\nstart_time=0.000000\nTAG:title=Начало\n[/CHAPTER]\n[CHAPTER]\nstart_time=5.500000\n[/CHAPTER]\n[FORMAT]\nduration=12.5\n[/FORMAT]\n";
        let i = parse(s).unwrap();
        assert_eq!((i.w, i.h, i.video, i.audio, i.duration), (2160, 3840, true, true, 12.5));
        let mut l = i.clone();
        l.limit((1920, 1080), 60.0);
        assert_eq!((l.w, l.h, l.full), (1080, 1920, (2160, 3840)));
        for (full, max, out) in [(50.0, 30.0, 25.0), (59.94, 60.0, 59.94), (60.0, 59.0, 60.0), (120.0, 60.0, 60.0), (120.0, 30.0, 30.0), (24.0, 30.0, 24.0), (144.0, 60.0, 48.0)] {
            l.full_fps = full;
            l.limit((1280, 720), max);
            assert!((l.fps - out).abs() < 0.01, "{full} {max} {}", l.fps);
        }
        // Пометки цвета нет, кадр большой: BT.709. Формат неизвестен: цвет не прореживаем.
        assert!(i.hd && i.guess && !i.flat);
        let f = parse("[STREAM]\ncodec_type=video\nwidth=720\nheight=576\npix_fmt=yuv420p\ncolor_space=smpte170m\navg_frame_rate=25/1\n[/STREAM]").unwrap();
        assert!(!f.hd && !f.guess && f.yuv && f.plain);
        let f = parse("[STREAM]\ncodec_type=video\nwidth=3840\nheight=2160\npix_fmt=yuva444p\navg_frame_rate=25/1\n[/STREAM]").unwrap();
        assert!(!f.yuv);
        assert_eq!(i.codec, "hevc");
        assert_eq!(i.full, (2160, 3840));
        assert_eq!(i.chapters, [(0.0, "Начало".into()), (5.5, String::new())]);
        assert_eq!(i.audios, [Track { file: None, label: Label { lang: Some(0), text: "Дубляж".into(), ..Label::default() }, codec: "dts".into(), main: true, ..Track::default() }]);
        assert_eq!((i.audios[0].label.to_string(), i.subs[0].label.to_string()), ("Russian · Дубляж".into(), "Track 1".into()));
        assert!((i.fps - 29.97).abs() < 0.01);
        assert_eq!(parse(""), None);
    }
    #[test]
    fn clock_stops_and_runs() {
        let mut c = Clock { t: 5.0, at: Instant::now(), run: false, rate: 2.0 };
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(c.now(), 5.0);
        c.set(5.0, true);
        std::thread::sleep(Duration::from_millis(30));
        assert!(c.now() >= 5.06);
    }
}
