//! Запасной движок: внешний ffmpeg.exe. Запускается только для файлов,
//! которые Windows не открывает. Кадры и звук идут через каналы (pipe).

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
const RATE: u32 = 48000;

/// Ищет программу рядом с blik.exe, затем в PATH.
fn tool(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH").unwrap_or_default();
    exe.into_iter().chain(std::env::split_paths(&path)).filter(|d| d.is_absolute()).map(|d| d.join(name)).find(|p| p.is_file())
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
}
impl Track {
    /// Субтитры Blu-ray и DVD это картинки, показать их текстом нельзя.
    pub fn is_picture(&self) -> bool {
        matches!(self.codec.as_str(), "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub")
    }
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
    /// Больше Full HD: программно такое не вытянуть.
    pub big: bool,
    /// Размер кадра в файле, до уменьшения.
    pub full: (u32, u32),
    pub hdr: bool,
    /// Частота кадров в файле: fps не больше 60.
    pub full_fps: f64,
    /// Главы: начало в секундах и название.
    pub chapters: Vec<(f64, String)>,
    /// Шрифты для субтитров: номер вложения и размер в байтах.
    pub fonts: Vec<(usize, u64)>,
}

pub fn probe(path: &Path) -> Option<Info> {
    let out = Command::new(tool("ffprobe.exe")?)
        .args(["-v", "error", "-of", "default", "-show_entries"])
        .arg("stream=codec_type,codec_name,width,height,avg_frame_rate,r_frame_rate,sample_aspect_ratio,color_transfer,extradata_size:stream_tags=language,title,filename,mimetype:stream_disposition=attached_pic,default:stream_side_data=rotation:format=duration:chapter=start_time:chapter_tags=title")
        .arg("-i")
        .arg(path)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse(&String::from_utf8_lossy(&out.stdout))
}

fn ratio(v: &str) -> Option<f64> {
    let (a, b) = v.split_once(['/', ':'])?;
    let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
    (a > 0.0 && b > 0.0).then(|| a / b)
}

fn parse(s: &str) -> Option<Info> {
    let mut i = Info::default();
    let mut extra = 0;
    for sect in s.split("[STREAM]").skip(1) {
        let sect = sect.split("[/STREAM]").next().unwrap_or("");
        let get = |k: &str| sect.lines().find_map(|l| l.trim().strip_prefix(k)?.strip_prefix('='));
        let track = |n: usize| {
            let lang = get("TAG:language").filter(|l| *l != "und" && !l.is_empty());
            let no = lang.and_then(track_no);
            // Код языка, которого нет в нашем списке, показываем как есть.
            let parts = [lang.filter(|_| no.is_none()), get("TAG:title").filter(|t| !t.is_empty())];
            let text = parts.into_iter().flatten().collect::<Vec<_>>().join(" · ");
            let label = Label { near: false, lang: no, n: if no.is_none() && text.is_empty() { n + 1 } else { 0 }, text };
            Track { file: None, label, codec: get("codec_name").unwrap_or("").into(), main: get("DISPOSITION:default") == Some("1") }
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
                let (mut w, mut h) = (w * get("sample_aspect_ratio").and_then(ratio).unwrap_or(1.0), h);
                let rot: f64 = get("rotation").and_then(|v| v.parse().ok()).unwrap_or(0.0);
                if (rot.abs() as i32) % 180 == 90 {
                    (w, h) = (h, w);
                }
                // Через канал идут несжатые кадры, поэтому не больше Full HD.
                let k = (1920.0 / w.max(h)).min(1080.0 / w.min(h)).min(1.0);
                i.big = k < 1.0;
                i.full = (w.round() as u32, h.round() as u32);
                i.w = ((w * k / 2.0).round() as u32 * 2).max(2);
                i.h = ((h * k / 2.0).round() as u32 * 2).max(2);
                let fps = get("avg_frame_rate").and_then(ratio).or_else(|| get("r_frame_rate").and_then(ratio)).unwrap_or(25.0);
                i.fps = fps.clamp(1.0, 60.0);
                i.full_fps = fps;
                i.hdr = matches!(get("color_transfer"), Some("smpte2084" | "arib-std-b67"));
                i.codec = get("codec_name").unwrap_or("").into();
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

/// Один кадр в PNG: для форматов фото, которых нет в Windows (PSD, TGA, EXR...).
pub fn still(path: &Path) -> Option<Vec<u8>> {
    let out = Command::new(tool("ffmpeg.exe")?)
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-c:v", "png", "-compression_level", "1", "-f", "image2pipe", "-"])
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (!out.stdout.is_empty()).then_some(out.stdout)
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

/// Сохраняет в полном размере первый кадр не раньше at.
pub fn save_frame(path: &Path, at: f64, out: &Path) -> bool {
    let Some(exe) = tool("ffmpeg.exe") else { return false };
    let mut c = Command::new(exe);
    c.args(["-v", "error", "-nostdin", "-n"]);
    if at > 0.0 {
        c.args(["-ss", &format!("{at:.4}")]);
    }
    c.arg("-i").arg(path).args(["-map", "0:V:0", "-frames:v", "1", "-vf", "scale=trunc(iw*sar/2)*2:ih,setsar=1", "-c:v", "png"]).arg(out);
    let _ = c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    out.is_file()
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
            vf += ",zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv";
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
        let out = c
            .arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &format!("scale={}:{}:flags=area", LOOK.0, LOOK.1), "-pix_fmt", "gray", "-f", "rawvideo", "-"])
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        lit_box(&out.stdout)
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
    fn now(&self) -> f64 {
        if self.run { self.t + self.at.elapsed().as_secs_f64() * self.rate } else { self.t }
    }
    fn set(&mut self, t: f64, run: bool) {
        (self.t, self.at, self.run) = (t, Instant::now(), run);
    }
}

struct Shared {
    hwnd: isize,
    msg: u32,
    id: u32,
    stop: AtomicBool,
    paused: AtomicBool,
    volume: AtomicU32,
    clock: Mutex<Clock>,
    frame: Mutex<(Vec<u8>, bool)>,
    alive: AtomicU32,
    /// Время показанного кадра (биты f64): часы звука могут его обгонять.
    shown: AtomicU64,
    /// Видео ещё не показало первый кадр: звук ждёт.
    hold: AtomicBool,
}

pub const EV_FRAME: usize = 1;
pub const EV_END: usize = 2;
/// Звуковое устройство сменилось: продолжить с того же места на новом.
pub const EV_SOUND: usize = 3;

impl Shared {
    fn post(&self, ev: usize) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(((self.id as usize) << 32) | ev), LPARAM(0));
        }
    }
    /// Ждёт, пока появится другое звуковое устройство; false, если ждать больше незачем.
    fn new_device(&self, bad: &Option<String>) -> bool {
        while !self.stop.load(Relaxed) && self.alive.load(Relaxed) > 1 {
            std::thread::sleep(Duration::from_millis(500));
            let now = sound::target_id();
            if now.is_some() && now != *bad {
                return true;
            }
        }
        false
    }

    fn done(&self) {
        if self.alive.fetch_sub(1, Relaxed) == 1 && !self.stop.load(Relaxed) {
            let mut c = self.clock.lock().unwrap();
            let t = c.now();
            c.set(t, false);
            self.post(EV_END);
        }
    }
}

struct Run {
    s: Arc<Shared>,
    kids: Vec<Child>,
}
impl Drop for Run {
    fn drop(&mut self) {
        self.s.stop.store(true, Relaxed);
        for k in &mut self.kids {
            let _ = k.kill();
            let _ = k.wait();
        }
    }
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
    /// Играем только звук, а видео показывает Media Foundation.
    lead: Option<Lead>,
}

impl Ff {
    pub fn open(hwnd: HWND, msg: u32, id: u32, path: &Path, info: Info, volume: f32, rate: f64, track: usize, sound: Option<PathBuf>, delay: f64, at: f64) -> Ff {
        let mut f = Ff { sound, lead: None, id, info, path: path.into(), target: (hwnd.0 as isize, msg), run: None, paused: false, volume, rate, track, delay, ended: false };
        f.start(at);
        f
    }

    /// Один звук из отдельного файла; место и паузу задают часы видео.
    pub fn sound(hwnd: HWND, msg: u32, id: u32, file: &Path, volume: f32, rate: f64, delay: f64, lead: Lead, at: f64) -> Ff {
        let info = Info { audio: true, ..Info::default() };
        let mut f = Ff { id, info, path: file.into(), target: (hwnd.0 as isize, msg), run: None, paused: false, volume, rate, track: 0, delay, ended: false, sound: None, lead: Some(lead) };
        f.start(at);
        f
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Меняет настройки звука; действуют со следующего seek.
    pub fn tune(&mut self, rate: f64, delay: f64) {
        (self.rate, self.delay) = (rate, delay);
    }

    fn start(&mut self, at: f64) {
        self.run = None;
        self.ended = false;
        let Some(exe) = tool("ffmpeg.exe") else { return };
        let with_audio = self.info.audio || self.sound.is_some();
        let s = Arc::new(Shared {
            hwnd: self.target.0,
            msg: self.target.1,
            id: self.id,
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(self.paused),
            volume: AtomicU32::new(self.volume.to_bits()),
            clock: Mutex::new(Clock { t: at, at: Instant::now(), run: false, rate: self.rate }),
            frame: Mutex::new((Vec::new(), false)),
            alive: AtomicU32::new(self.info.video as u32 + with_audio as u32),
            shown: AtomicU64::new(at.to_bits()),
            hold: AtomicBool::new(self.info.video),
        });
        let mut run = Run { s: s.clone(), kids: Vec::new() };
        let base = |pre: &[&str], at: f64, file: &Path| {
            let mut c = Command::new(&exe);
            c.args(["-v", "error", "-nostdin"]).args(pre);
            // Перемотка на ноль ломает FLV и WebP.
            if at > 0.0 {
                c.args(["-ss", &format!("{at:.3}")]);
            }
            c.arg("-i").arg(file);
            c.creation_flags(NO_WINDOW).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
            c
        };
        if self.info.video {
            // Аппаратный декодер стартует почти секунду, поэтому только для 4K.
            let hw = self.hardware();
            let mut c = base(if hw { &["-hwaccel", "d3d11va"] } else { &[] }, at, &self.path);
            let vf = format!("fps={},scale={}:{}:flags=bilinear", self.info.fps, self.info.w, self.info.h);
            // V (не v) пропускает обложки альбомов.
            c.args(["-map", "0:V:0", "-an", "-sn", "-vf", &vf, "-pix_fmt", "bgra", "-f", "rawvideo", "-"]);
            match c.spawn() {
                Ok(mut k) => {
                    let out = k.stdout.take().unwrap();
                    run.kids.push(k);
                    let (s, i) = (s.clone(), self.info.clone());
                    std::thread::spawn(move || {
                        video(&s, out, &i, at);
                        s.hold.store(false, Relaxed);
                        s.done();
                    });
                }
                Err(_) => {
                    s.hold.store(false, Relaxed);
                    s.done();
                }
            }
        }
        if with_audio {
            // Сдвиг: читаем звук с другого места, а чего нет до начала файла, дополняем тишиной.
            let from = at - self.delay;
            let mut c = base(&[], from.max(0.0), self.sound.as_ref().unwrap_or(&self.path));
            c.args(["-map", &format!("0:a:{}", if self.sound.is_some() { 0 } else { self.track }), "-vn", "-sn"]);
            let mut af = vec![];
            if from < 0.0 {
                af.push(format!("adelay={:.0}:all=1", -from * 1000.0));
            }
            if self.rate != 1.0 {
                af.push(format!("atempo={}", self.rate));
            }
            if !af.is_empty() {
                c.args(["-af", &af.join(",")]);
            }
            c.args(["-ac", "2", "-ar", "48000", "-f", "f32le", "-"]);
            match c.spawn() {
                Ok(mut k) => {
                    let out = k.stdout.take().unwrap();
                    run.kids.push(k);
                    let (s, rate, lead) = (s.clone(), self.rate, self.lead.clone());
                    std::thread::spawn(move || {
                        let (mut dev, mut began) = (None, false);
                        let moved = match audio(&s, out, at, rate, lead, &mut dev, &mut began) {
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
                    });
                }
                Err(_) => s.done(),
            }
        }
        self.run = Some(run);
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
        (((t * self.info.fps - 0.1).ceil() + d - 0.3) / self.info.fps).max(0.0)
    }
    /// Помогает ли ffmpeg видеокарта; false значит, что точно нет.
    pub fn hardware(&self) -> bool {
        self.info.big && matches!(self.info.codec.as_str(), "h264" | "hevc" | "vp9" | "av1")
    }
    pub fn seek(&mut self, t: f64) {
        self.start(t.max(0.0));
    }
    /// Запущенные ffmpeg.
    pub fn processes(&self) -> impl Iterator<Item = HANDLE> {
        use std::os::windows::io::AsRawHandle;
        self.run.iter().flat_map(|r| &r.kids).map(|k| HANDLE(k.as_raw_handle()))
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

fn video(s: &Shared, mut out: impl Read, i: &Info, start: f64) {
    let mut buf = vec![0u8; i.w as usize * i.h as usize * 4];
    let mut n = 0u64;
    while !s.stop.load(Relaxed) && out.read_exact(&mut buf).is_ok() {
        let pts = start + n as f64 / i.fps;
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
            if s.stop.load(Relaxed) {
                return;
            }
            let (d, run, rate) = {
                let c = s.clock.lock().unwrap();
                (pts - c.now(), c.run, c.rate)
            };
            if !run {
                std::thread::sleep(Duration::from_millis(20));
            } else if d > 0.001 {
                std::thread::sleep(Duration::from_secs_f64((d / rate).min(0.05)));
            } else {
                late = -d;
                break;
            }
        }
        n += 1;
        if late * i.fps < 3.0 || n.is_multiple_of(8) {
            let mut g = s.frame.lock().unwrap();
            std::mem::swap(&mut g.0, &mut buf);
            s.shown.store(pts.to_bits(), Relaxed);
            g.1 = true;
            drop(g);
            buf.resize(i.w as usize * i.h as usize * 4, 0);
            s.post(EV_FRAME);
            s.hold.store(false, Relaxed);
        }
    }
}

/// Играет звук; true, если пора перейти на другое устройство.
/// name: имя нашего устройства, began: звук уже пошёл.
fn audio(s: &Shared, mut out: impl Read, start: f64, rate: f64, lead: Option<Lead>, name: &mut Option<String>, began: &mut bool) -> Result<bool> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let mut turn = sound::turn();
        let (dev, id) = sound::target()?;
        *name = Some(id.clone());
        let cl: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
        let mut looked = Instant::now();
        let fmt = WAVEFORMATEX {
            wFormatTag: 3, // IEEE float
            nChannels: 2,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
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
        let size = cl.GetBufferSize()?;
        let rc: IAudioRenderClient = cl.GetService()?;
        let mut buf = vec![0u8; size as usize * 8];
        let mut lim = crate::boost::Limiter::default();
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
                std::thread::sleep(Duration::from_millis(10));
                continue;
            }
            let pad = cl.GetCurrentPadding()?;
            if looked.elapsed() > Duration::from_millis(1500) || turn != sound::turn() {
                (looked, turn) = (Instant::now(), sound::turn());
                let now = sound::target_id();
                if now.is_some() && now != *name {
                    let _ = cl.Stop();
                    return Ok(true);
                }
            }
            if eof && pad == 0 {
                break;
            }
            let free = size - pad;
            if quiet > 0 && free > 0 {
                let n = quiet.min(free as i64);
                rc.GetBuffer(n as u32)?;
                rc.ReleaseBuffer(n as u32, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
                (written, quiet, moved) = (written + n as u64, quiet - n, moved - n);
            } else if !eof && free >= RATE / 50 {
                let want = free as usize * 8;
                let mut got = 0;
                while got < want {
                    match out.read(&mut buf[got..want]) {
                        Ok(0) | Err(_) => {
                            eof = true;
                            break;
                        }
                        Ok(k) => got += k,
                    }
                }
                if let Some(l) = lead.as_ref().filter(|_| written == 0 && moved == 0 && got > 0) {
                    // Пока ffmpeg запускался, видео ушло вперёд: догоняем до первого звука.
                    cut = (((l.lock().unwrap().now() - start) / rate * RATE as f64) as i64).max(0);
                }
                let skip = cut.min((got / 8) as i64);
                (cut, moved) = (cut - skip, moved + skip);
                let frames = (got / 8) as u32 - skip as u32;
                if frames == 0 && !eof {
                    continue;
                }
                if frames > 0 {
                    let v = f32::from_bits(s.volume.load(Relaxed));
                    let dst = std::slice::from_raw_parts_mut(rc.GetBuffer(frames)? as *mut f32, frames as usize * 2);
                    for (d, b) in dst.iter_mut().zip(buf[skip as usize * 8..].chunks_exact(4)) {
                        *d = f32::from_le_bytes([b[0], b[1], b[2], b[3]]) * v.min(1.0);
                    }
                    if v > 1.0 {
                        dst.chunks_exact_mut(2).for_each(|c| lim.run(c, v, RATE));
                    }
                    rc.ReleaseBuffer(frames, 0)?;
                    written += frames as u64;
                }
            }
            if !running {
                cl.Start()?;
                running = true;
                *began = true;
            }
            let played = written.saturating_sub(cl.GetCurrentPadding()? as u64);
            let place = start + (played as i64 + moved) as f64 / RATE as f64 * rate;
            if let Some(l) = lead.as_ref().filter(|_| checked.elapsed() > Duration::from_millis(300) && cut == 0 && quiet == 0) {
                checked = Instant::now();
                let l = l.lock().unwrap();
                let gap = (l.now() - place) / rate;
                // Одиночный скачок часов ещё не повод трогать звук.
                off = if l.run && gap.abs() > 0.05 { off + 1 } else { 0 };
                if off >= 3 {
                    off = 0;
                    let n = (gap * RATE as f64) as i64;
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
    fn parses_probe() {
        let s = "[STREAM]\ncodec_name=mjpeg\ncodec_type=video\nwidth=500\nheight=500\nDISPOSITION:attached_pic=1\n[/STREAM]\n\
                 [STREAM]\ncodec_name=hevc\ncodec_type=video\nwidth=3840\nheight=2160\nsample_aspect_ratio=1:1\navg_frame_rate=30000/1001\nDISPOSITION:attached_pic=0\n[SIDE_DATA]\nrotation=-90\n[/SIDE_DATA]\n[/STREAM]\n\
                 [STREAM]\ncodec_name=dts\ncodec_type=audio\navg_frame_rate=0/0\nDISPOSITION:default=1\nTAG:language=rus\nTAG:title=Дубляж\n[/STREAM]\n[STREAM]\ncodec_name=subrip\ncodec_type=subtitle\n[/STREAM]\n[CHAPTER]\nstart_time=0.000000\nTAG:title=Начало\n[/CHAPTER]\n[CHAPTER]\nstart_time=5.500000\n[/CHAPTER]\n[FORMAT]\nduration=12.5\n[/FORMAT]\n";
        let i = parse(s).unwrap();
        assert_eq!((i.w, i.h, i.video, i.audio, i.duration), (1080, 1920, true, true, 12.5));
        assert_eq!(i.codec, "hevc");
        assert_eq!(i.full, (2160, 3840));
        assert_eq!(i.chapters, [(0.0, "Начало".into()), (5.5, String::new())]);
        assert_eq!(i.audios, [Track { file: None, label: Label { lang: Some(0), text: "Дубляж".into(), ..Label::default() }, codec: "dts".into(), main: true }]);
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
