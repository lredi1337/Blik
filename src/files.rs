//! Типы файлов, список папки, настройки, теги аудио.

use crate::lang::trf;
use crate::keys::{self, Keys};
use crate::settings::{self, Opts};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Music_Artist, PKEY_Title};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::Shell::*;
use windows::core::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Image,
    Video,
    Audio,
}

pub const IMAGE: &[&str] = &[
    "jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "bmp", "dib", "webp", "heic", "heif", "hif", "avif", "jxl", "jxr", "wdp", "hdp", "tif", "tiff",
    "ico", "cur", "svg", "dds", "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "srf", "sr2", "orf", "raf", "rw2", "rwl", "pef", "srw", "x3f", "erf", "3fr",
    "kdc", "mrw", "raw", "psd", "tga", "exr", "hdr", "pcx", "ppm", "pgm", "pbm", "pnm", "pam", "qoi", "jp2", "j2k", "sgi", "xbm", "xpm", "ff",
];
pub const VIDEO: &[&str] = &[
    "mp4", "m4v", "mkv", "webm", "mov", "avi", "wmv", "asf", "flv", "f4v", "mpg", "mpeg", "mpe", "m1v", "m2v", "vob", "ts", "m2ts", "mts", "tp", "3gp", "3g2",
    "ogv", "ogm", "rm", "rmvb", "divx", "mxf", "dv", "y4m", "nut", "wtv", "h264", "h265", "hevc", "264", "265", "ivf", "swf", "amv", "bik", "roq",
];
pub const AUDIO: &[&str] = &[
    "mp3", "flac", "wav", "m4a", "m4b", "aac", "ogg", "oga", "opus", "wma", "aif", "aiff", "aifc", "ape", "wv", "tta", "tak", "dsf", "dff", "ac3", "eac3",
    "dts", "dtshd", "thd", "mka", "mpc", "mp2", "mp1", "amr", "au", "snd", "caf", "alac", "w64", "ra", "spx", "voc", "weba", "gsm", "shn",
];

pub fn kind(p: &Path) -> Option<Kind> {
    let e = p.extension()?.to_str()?.to_ascii_lowercase();
    let e = e.as_str();
    if IMAGE.contains(&e) {
        Some(Kind::Image)
    } else if VIDEO.contains(&e) {
        Some(Kind::Video)
    } else if AUDIO.contains(&e) {
        Some(Kind::Audio)
    } else {
        None
    }
}

pub fn pattern() -> String {
    [IMAGE, VIDEO, AUDIO, &["m3u", "m3u8"]].concat().iter().map(|e| format!("*.{e}")).collect::<Vec<_>>().join(";")
}

/// Медиафайлы папки в том же порядке, что в Проводнике.
pub fn siblings(p: &Path) -> Vec<PathBuf> {
    let Some(dir) = p.parent() else { return vec![p.into()] };
    let mut v: Vec<(HSTRING, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .map(|e| e.path())
        .filter(|f| kind(f).is_some() || f == p)
        .map(|f| (HSTRING::from(f.file_name().unwrap_or_default()), f))
        .collect();
    v.sort_by(|a, b| unsafe { StrCmpLogicalW(&a.0, &b.0) }.cmp(&0));
    v.into_iter().map(|x| x.1).collect()
}

pub fn is_playlist(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("m3u") || e.eq_ignore_ascii_case("m3u8"))
}

/// Естественный порядок, как в Проводнике: «2» раньше «10».
pub fn sort(v: &mut [PathBuf]) {
    v.sort_by(|a, b| unsafe { StrCmpLogicalW(&HSTRING::from(a.as_path()), &HSTRING::from(b.as_path())) }.cmp(&0));
}

/// Больше в очереди не держим.
pub const QUEUE: usize = 5000;

/// Собирает файлы, папки и плейлисты в продолжение очереди have; лишнее и повторы выбрасывает.
/// true: всё не поместилось, дальше предела не читаем.
pub fn gather(mut from: Vec<PathBuf>, have: &[PathBuf]) -> (Vec<PathBuf>, bool) {
    sort(&mut from);
    // Диски, которые молчат, пропускаем сразу: иначе окно ждало бы каждый файл с них.
    let root = |p: &Path| p.ancestors().last().unwrap_or(p).to_path_buf();
    let mut dead: Vec<(PathBuf, bool)> = vec![];
    from.retain(|p| {
        let r = root(p);
        let known = dead.iter().find(|d| d.0 == r).map(|d| d.1);
        !known.unwrap_or_else(|| {
            let q = r.clone();
            let off = !r.as_os_str().is_empty() && quick(WAIT * 2, move || q.exists()).is_none();
            dead.push((r, off));
            off
        })
    });
    let room = QUEUE.saturating_sub(have.len());
    let mut seen: std::collections::HashSet<PathBuf> = have.iter().cloned().collect();
    let mut v = vec![];
    for p in from {
        let part = if is_playlist(&p) {
            // Порядок в плейлисте задал человек.
            small(&p).map(|b| parse_playlist(&crate::subs::decode(&b), p.parent().unwrap_or(Path::new("")))).unwrap_or_default()
        } else if p.is_dir() {
            siblings(&p.join("_"))
        } else {
            vec![p]
        };
        for p in part {
            if kind(&p).is_none() || seen.contains(&p) {
                continue;
            }
            if v.len() == room {
                return (v, true);
            }
            seen.insert(p.clone());
            v.push(p);
        }
    }
    (v, false)
}

fn parse_playlist(s: &str, dir: &Path) -> Vec<PathBuf> {
    s.lines()
        .map(|l| l.trim().trim_start_matches('\u{feff}'))
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.contains("://"))
        .map(|l| dir.join(l.replace('/', "\\")))
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect()
}

/// Файлы из папки плейлиста и глубже пишем коротко: папку можно перенести целиком.
fn playlist_text(list: &[PathBuf], dir: &Path) -> String {
    let line = |p: &PathBuf| {
        let s = p.strip_prefix(dir).unwrap_or(p).display().to_string();
        // Имя с # в начале читалось бы как комментарий, а пробел в начале строки пропал бы.
        let odd = s.starts_with(|c: char| c == '#' || c == '\u{feff}' || c.is_whitespace());
        format!("{}{s}\n", if odd { ".\\" } else { "" })
    };
    std::iter::once("#EXTM3U\n".to_string()).chain(list.iter().map(line)).collect()
}

pub fn save_playlist(to: &Path, list: &[PathBuf]) -> bool {
    std::fs::write(to, playlist_text(list, to.parent().unwrap_or(Path::new("")))).is_ok()
}

/// Сколько вопросов к дискам ещё ждут ответа.
static ASKING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// Спрашивает о файлах, но ждёт не дольше ms миллисекунд: пропавшая сеть молчит до минуты,
/// а окно должно жить. None: ответа нет.
pub fn quick<T: Send + 'static>(ms: u64, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    use std::sync::atomic::Ordering::Relaxed;
    if ASKING.load(Relaxed) >= 8 {
        return None;
    }
    let (to, from) = std::sync::mpsc::channel();
    ASKING.fetch_add(1, Relaxed);
    std::thread::spawn(move || {
        let v = f();
        ASKING.fetch_sub(1, Relaxed);
        let _ = to.send(v);
    });
    from.recv_timeout(std::time::Duration::from_millis(ms)).ok()
}

/// Столько окно готово ждать ответа диска.
pub const WAIT: u64 = 700;

/// Есть ли такой файл; молчащий диск значит «нет».
pub fn there(p: &Path) -> bool {
    let p = p.to_path_buf();
    quick(WAIT, move || p.is_file()).unwrap_or(false)
}

pub fn is_folder(p: &Path) -> bool {
    let p = p.to_path_buf();
    quick(WAIT, move || p.is_dir()).unwrap_or(false)
}

/// По чему узнаём тот же самый файл: размер и время изменения.
pub type Stamp = (u64, std::time::SystemTime);

pub fn stamp(p: &Path) -> Option<Stamp> {
    let m = std::fs::File::open(p).and_then(|f| f.metadata()).ok()?;
    Some((m.len(), m.modified().ok()?))
}

/// Почему файл не читается, если дело не в формате.
pub struct Trouble {
    pub why: String,
    /// Пропал весь диск или сеть: файл может вернуться.
    pub away: bool,
}

pub fn trouble(p: &Path) -> Option<Trouble> {
    use crate::lang::{tr, trf};
    let root = p.ancestors().last().filter(|r| !r.as_os_str().is_empty());
    let away = |r: &Path| Trouble { why: trf("e_disk", &[&r.display().to_string().trim_end_matches('\\')]), away: true };
    let file = p.to_path_buf();
    let base = root.map(Path::to_path_buf);
    let asked = quick(WAIT, move || match std::fs::File::open(&file) {
        Ok(f) => Ok(f.metadata().is_ok_and(|m| m.len() == 0)),
        Err(e) => Err((e.raw_os_error().unwrap_or(0), base.is_some_and(|r| !r.exists()))),
    });
    let say = |s: &'static str| Some(Trouble { why: tr(s).into(), away: false });
    match (asked, root) {
        (Some(Ok(empty)), _) => if empty { say("e_empty") } else { None },
        (Some(Err((32 | 33, _))), _) => say("e_busy"),
        (Some(Err((5, false))), _) => say("e_denied"),
        // Устройство не готово или не подключено, сеть пропала.
        (Some(Err((21 | 53 | 55 | 59 | 64 | 67 | 121 | 1006 | 1110 | 1167 | 1231 | 1232, _) | (_, true))) | None, Some(r)) => Some(away(r)),
        _ => say("e_missing"),
    }
}

/// Фото, которое Windows обычно открывает сама.
pub fn plain_photo(p: &Path) -> bool {
    let e = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    ["jpg", "jpeg", "jpe", "jfif", "png", "gif", "bmp", "dib", "ico", "cur", "svg", "jxr", "wdp", "hdp"].contains(&e.as_str())
}

/// Весь файл, если он не слишком велик: под видом списка или рисунка бывает что угодно.
pub fn small(p: &Path) -> Option<Vec<u8>> {
    use std::io::Read;
    const MOST: u64 = 64 << 20;
    let mut b = vec![];
    let n = std::fs::File::open(p).ok()?.take(MOST + 1).read_to_end(&mut b).ok()?;
    (n as u64 <= MOST).then_some(b)
}

/// Пишет файл целиком или никак: сбой посреди записи не должен стереть прежний.
pub fn put(p: &Path, s: &str) -> bool {
    let mut new = p.as_os_str().to_owned();
    new.push(".new");
    let new = PathBuf::from(new);
    std::fs::write(&new, s).is_ok() && std::fs::rename(&new, p).is_ok() || std::fs::write(p, s).is_ok()
}

fn queue_file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-queue.m3u8"))
}

/// Запоминает очередь и место в ней.
pub fn keep_queue(list: &[PathBuf], now: Option<&Path>) {
    let Some(f) = queue_file() else { return };
    let at = list.iter().position(|p| Some(p.as_path()) == now).unwrap_or(0);
    let s = format!("#EXTM3U\n#BLIK-NOW:{at}\n{}", playlist_text(list, f.parent().unwrap_or(Path::new(""))).trim_start_matches("#EXTM3U").trim_start());
    if std::fs::read_to_string(&f).ok().as_ref() != Some(&s) {
        put(&f, &s);
    }
}

pub fn has_queue() -> bool {
    queue_file().and_then(|f| f.metadata().ok()).is_some_and(|m| m.len() > 0)
}

/// Прежняя очередь и номер файла, на котором её оставили. Пропавшие файлы не берём.
pub fn kept_queue() -> Option<(Vec<PathBuf>, usize)> {
    let f = queue_file()?;
    let s = std::fs::read_to_string(&f).ok()?;
    let at = s.lines().find_map(|l| l.strip_prefix("#BLIK-NOW:")?.parse::<usize>().ok()).unwrap_or(0);
    let all = parse_playlist(&s, f.parent()?);
    let now = all.get(at).cloned();
    let v: Vec<PathBuf> = all.into_iter().filter(|p| p.is_file()).collect();
    let at = v.iter().position(|p| Some(p) == now.as_ref()).unwrap_or(0);
    (!v.is_empty()).then_some((v, at))
}

fn forget_queue() {
    if let Some(f) = queue_file().filter(|f| f.exists()) {
        let _ = std::fs::write(f, "");
    }
}

/// Анимированные WebP и APNG показывает видеодвижок: WIC даёт только первый кадр.
pub fn animated_still(p: &Path) -> bool {
    use std::io::Read;
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if !matches!(ext.as_str(), "webp" | "png" | "apng") {
        return false;
    }
    let mut b = [0u8; 4096];
    let Ok(n) = std::fs::File::open(p).and_then(|mut f| f.read(&mut b)) else { return false };
    let b = &b[..n];
    if b.starts_with(b"RIFF") {
        return n > 20 && &b[12..16] == b"VP8X" && b[20] & 2 != 0;
    }
    b.starts_with(b"\x89PNG") && b.windows(4).take_while(|w| w != b"IDAT").any(|w| w == b"acTL")
}

#[derive(Default)]
pub struct Tags {
    pub title: String,
    pub artist: String,
    /// Обложка BGRA.
    pub art: Option<(u32, u32, Vec<u8>)>,
    /// Поправка громкости, дБ.
    pub gain: Option<f32>,
}

pub fn tags(p: &Path) -> Tags {
    let mut t = Tags { gain: crate::fx::replay_gain(p), ..Tags::default() };
    unsafe {
        let hp = HSTRING::from(p);
        if let Ok(s) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(&hp, None, GPS_DEFAULT) {
            let get = |k| -> String {
                let Ok(v) = s.GetValue(k) else { return String::new() };
                let Ok(w) = PropVariantToStringAlloc(&v) else { return String::new() };
                let r = w.to_string().unwrap_or_default();
                CoTaskMemFree(Some(w.0 as _));
                r
            };
            t.title = get(&PKEY_Title);
            t.artist = get(&PKEY_Music_Artist);
        }
        t.art = art(&hp);
    }
    t
}

unsafe fn art(p: &HSTRING) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(p, None).ok()?;
        let hb = f.GetImage(SIZE { cx: 640, cy: 640 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let mut bm = BITMAP::default();
        GetObjectW(hb.into(), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as _));
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut px = vec![0u8; (w * h * 4).max(0) as usize];
        let dc = GetDC(None);
        let n = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(hb.into());
        if n == 0 || w == 0 {
            return None;
        }
        px.chunks_exact_mut(4).for_each(|c| c[3] = 255);
        Some((w as u32, h as u32, px))
    }
}

/// Уменьшает обложку до 12x12: растянутая на окно, она даёт размытый фон без шейдеров.
pub fn tiny(w: u32, h: u32, px: &[u8]) -> Vec<u8> {
    const N: usize = 12;
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(N * N * 4);
    for y in 0..N {
        for x in 0..N {
            let (y0, x0) = (y * h / N, x * w / N);
            let (y1, x1) = (((y + 1) * h / N).max(y0 + 1), ((x + 1) * w / N).max(x0 + 1));
            let (mut s, mut n) = ([0u32; 3], 0);
            for j in y0..y1 {
                for i in x0..x1 {
                    let p = &px[(j * w + i) * 4..];
                    (0..3).for_each(|k| s[k] += p[k] as u32);
                    n += 1;
                }
            }
            out.extend(s.map(|v| (v / n) as u8));
            out.push(255);
        }
    }
    out
}

/// Можно ли записать настройки рядом с программой. Если нельзя, язык спрашивать незачем:
/// ответ не сохранится, и вопрос появлялся бы при каждом запуске.
fn can_write(ini: &Path) -> bool {
    let probe = ini.with_extension(format!("{}.tmp", std::process::id()));
    let ok = std::fs::File::create_new(&probe).is_ok();
    if ok {
        let _ = std::fs::remove_file(&probe);
    }
    ok
}

pub struct Config {
    pub volume: f32,
    pub w: i32,
    pub h: i32,
    pub max: bool,
    /// Язык надписей; пусто: как в Windows.
    pub lang: String,
    /// Самый первый запуск: настроек ещё нет, пора спросить язык.
    pub fresh: bool,
    pub opts: Opts,
    pub keys: Keys,
    /// Сколько видео и музыки открыто и скольким из них понадобился ffmpeg.
    pub opened: (u32, u32),
    /// Звуковое устройство, выбранное вместо системного.
    pub device: Option<crate::sound::Device>,
    /// Нынешний профиль и настройки остальных.
    pub profile: u8,
    pub others: [Option<Opts>; PROFILES],
}

pub const PROFILES: usize = 3;

impl Config {
    fn path() -> Option<PathBuf> {
        Some(std::env::current_exe().ok()?.with_file_name("blik.ini"))
    }
    pub fn load() -> Config {
        let p = Self::path();
        let mut c = Self::parse(&p.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default());
        c.fresh = p.is_some_and(|p| !p.exists() && can_write(&p));
        c
    }
    fn parse(s: &str) -> Config {
        let mut c = Config { volume: 0.8, w: 1100, h: 680, max: false, lang: String::new(), fresh: false, opts: settings::defaults(), keys: keys::defaults(), opened: (0, 0), device: None, profile: 0, others: [None; PROFILES] };
        // До появления переводов плеер был только русским: у прежних хозяев ничего не меняем.
        if !s.is_empty() && !s.lines().any(|l| l.starts_with("language=")) {
            c.lang = "ru".into();
        }
        for (k, v) in s.lines().filter_map(|l| l.split_once('=')) {
            if k.trim() == "language" {
                c.lang = v.trim().into();
                continue;
            }
            if k.trim() == "device" {
                c.device = v.split_once('\t').map(|(id, name)| (id.into(), name.trim().into()));
                continue;
            }
            if let Some(i) = k.trim().strip_prefix("key_").and_then(|k| keys::BINDS.iter().position(|b| b.id == k)) {
                if let Some(n) = v.trim().parse().ok().filter(|n| *n == 0 || (*n < 0x400 && keys::allowed(*n))) {
                    c.keys[i] = n;
                }
                continue;
            }
            if let Some(i) = k.trim().strip_prefix("profile").and_then(|k| k.parse::<usize>().ok()).filter(|i| (1..=PROFILES).contains(i)) {
                let mut o = settings::defaults();
                v.split(',').filter_map(|p| p.split_once(':')).for_each(|(k, v)| put_opt(&mut o, k.trim(), v.trim()));
                c.others[i - 1] = Some(o);
                continue;
            }
            let Ok(n) = v.trim().parse::<f32>() else { continue };
            match k.trim() {
                "volume" => c.volume = n.clamp(0.0, 1.0),
                "w" => c.w = n.clamp(440.0, 8000.0) as i32,
                "h" => c.h = n.clamp(320.0, 8000.0) as i32,
                "max" => c.max = n != 0.0,
                "opened" => c.opened.0 = n as u32,
                "opened_ffmpeg" => c.opened.1 = n as u32,
                "profile" => c.profile = n.clamp(1.0, PROFILES as f32) as u8 - 1,
                k => put_opt(&mut c.opts, k, v.trim()),
            }
        }
        c
    }
    pub fn save(&self) {
        let Some(p) = Self::path() else { return };
        // Первая запись новой версией: прежние настройки оставляем рядом на случай возврата.
        if let Ok(old) = std::fs::read_to_string(&p)
            && made_by(&old) != Some(env!("CARGO_PKG_VERSION"))
        {
            let _ = std::fs::write(p.with_file_name("blik-old.ini"), old);
        }
        // Через соседний файл: сбой посреди записи не должен стереть настройки.
        let new = p.with_file_name("blik.ini.new");
        if std::fs::write(&new, self.text()).is_err() || std::fs::rename(&new, &p).is_err() {
            let _ = std::fs::remove_file(&new);
            let _ = std::fs::write(p, self.text());
        }
    }
    fn text(&self) -> String {
        let mut s = format!("version={}\n", env!("CARGO_PKG_VERSION"));
        s += &format!("volume={}\nw={}\nh={}\nmax={}\n", self.volume, self.w, self.h, self.max as u8);
        s += &format!("language={}\n", self.lang);
        s += &format!("opened={}\nopened_ffmpeg={}\n", self.opened.0, self.opened.1);
        if let Some((id, name)) = &self.device {
            s += &format!("device={id}\t{name}\n");
        }
        s + &self.portable()
    }

    /// Только то, что есть смысл переносить на другой компьютер.
    pub fn portable(&self) -> String {
        let mut s = String::new();
        for (i, (o, v)) in settings::OPTS.iter().zip(self.opts).enumerate() {
            // Своих наборов эквалайзера обычно нет.
            if i >= settings::MY && o.def == v {
                continue;
            }
            s += &format!("{}={v}\n", o.key);
        }
        for (b, k) in keys::BINDS.iter().zip(self.keys).filter(|(b, k)| b.def != *k) {
            s += &format!("key_{}={k}\n", b.id);
        }
        if self.profile > 0 || self.others.iter().any(Option::is_some) {
            s += &format!("profile={}\n", self.profile + 1);
        }
        for (i, o) in self.others.iter().enumerate().filter(|(i, _)| *i != self.profile as usize) {
            let Some(o) = o else { continue };
            // Пишем только отличия от обычного.
            let v: Vec<String> = settings::OPTS.iter().zip(o).filter(|(d, v)| d.def != **v).map(|(d, v)| format!("{}:{v}", d.key)).collect();
            s += &format!("profile{}={}\n", i + 1, v.join(","));
        }
        s
    }

    /// Берёт настройки из файла, сделанного portable; false: это не он.
    pub fn take(&mut self, s: &str) -> bool {
        let known = |l: &str| l.split_once('=').is_some_and(|(k, _)| settings::OPTS.iter().any(|o| o.key == k.trim()));
        if s.lines().filter(|l| known(l)).count() < 5 {
            return false;
        }
        let c = Self::parse(s);
        (self.opts, self.keys, self.profile, self.others) = (c.opts, c.keys, c.profile, c.others);
        true
    }

    /// Переходит к соседнему профилю; новый начинается с копии нынешнего.
    pub fn turn_profile(&mut self, d: i32) {
        self.others[self.profile as usize] = Some(self.opts);
        self.profile = (self.profile as i32 + d).rem_euclid(PROFILES as i32) as u8;
        if let Some(o) = self.others[self.profile as usize] {
            self.opts = o;
        }
    }
}

/// Какая версия записала настройки; у 0.1.0 пометки ещё не было.
fn made_by(s: &str) -> Option<&str> {
    s.lines().find_map(|l| l.strip_prefix("version=")).map(str::trim)
}

/// Непонятное и лишнее пропускаем: настройка останется обычной.
fn put_opt(opts: &mut Opts, k: &str, v: &str) {
    // Эквалайзер прежних версий: пять полос с шагом 3 дБ.
    if let Some(n) = k.strip_prefix("eq").and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=5).contains(n)) {
        return settings::old_band(opts, n - 1, v.parse().unwrap_or(4));
    }
    if let Some(i) = settings::OPTS.iter().position(|o| o.key == k)
        && let Some(n) = v.parse::<f32>().ok().filter(|n| *n >= 0.0 && *n < settings::OPTS[i].count() as f32)
    {
        opts[i] = n as u8;
    }
}

/// Собственная память процесса в байтах: то же число, что в Диспетчере задач.
pub fn memory(h: windows::Win32::Foundation::HANDLE) -> usize {
    use windows::Win32::System::ProcessStatus::*;
    let mut c = PROCESS_MEMORY_COUNTERS_EX2::default();
    let n = size_of_val(&c) as u32;
    c.cb = n;
    unsafe {
        if K32GetProcessMemoryInfo(h, &mut c as *mut _ as _, n).as_bool() {
            return c.PrivateWorkingSetSize;
        }
        // Старая Windows 10 такого числа не знает.
        let n = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        c.cb = n;
        let _ = K32GetProcessMemoryInfo(h, &mut c as *mut _ as _, n);
        c.PrivateUsage
    }
}

/// Где остановились в фильмах: строки «секунды<Tab>путь», новые сверху.
fn history() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-history.txt"))
}

/// Закладки: строки «секунды<Tab>имя<Tab>путь», файл с последними правками сверху.
fn marks_file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-marks.txt"))
}

pub fn marks(p: &Path) -> Vec<(f64, String)> {
    let s = marks_file().and_then(|f| std::fs::read_to_string(f).ok()).unwrap_or_default();
    read_marks(&s, &p.to_string_lossy())
}

pub fn set_marks(p: &Path, v: &[(f64, String)]) -> bool {
    let Some(file) = marks_file() else { return false };
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    // Через соседний файл: сбой посреди записи не должен стереть остальные закладки.
    let new = file.with_file_name("blik-marks.txt.new");
    std::fs::write(&new, with_marks(&old, &p.to_string_lossy(), v)).is_ok() && std::fs::rename(&new, &file).is_ok()
}

fn read_marks(s: &str, key: &str) -> Vec<(f64, String)> {
    let one = |l: &str| {
        let mut x = l.splitn(3, '\t');
        let (t, name, path) = (x.next()?.parse::<f64>().ok()?, x.next()?, x.next()?);
        (path == key && t.is_finite() && t >= 0.0).then(|| (t, name.to_string()))
    };
    let mut v: Vec<_> = s.lines().filter_map(one).collect();
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

fn with_marks(old: &str, key: &str, v: &[(f64, String)]) -> String {
    let own = v.iter().map(|(t, n)| format!("{t:.2}\t{}\t{key}", n.replace(['\t', '\r', '\n'], " ")));
    let rest = old.lines().filter(|l| l.splitn(3, '\t').nth(2).is_some_and(|p| p != key)).map(str::to_string);
    own.chain(rest).map(|l| l + "\n").collect()
}

/// Недавние файлы: путь в строке, новые сверху.
fn recent_file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-recent.txt"))
}

const RECENT: usize = 30;

/// Недавние файлы и пояснение к каждому: папка и место остановки.
pub fn recent() -> Vec<(PathBuf, String)> {
    let read = |p: Option<PathBuf>| p.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let places = read(history());
    read(recent_file())
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let p = PathBuf::from(l);
            let dir = p.parent().map(|d| d.file_name().unwrap_or(d.as_os_str()).to_string_lossy().into_owned()).unwrap_or_default();
            let at = places.lines().filter_map(|x| x.split_once('\t')).find(|x| x.1 == l).and_then(|x| x.0.parse().ok());
            (p, at.map_or(dir.clone(), |t| format!("{dir}  ·  {}", trf("left_at", &[&time(t)]))))
        })
        .collect()
}

/// Ставит файлы наверх списка; последний из new окажется первым.
pub fn add_recent(new: &[PathBuf]) {
    change_recent(|old| with_recent(old, new));
}

pub fn drop_recent(p: &Path) {
    let key = p.to_string_lossy();
    change_recent(|old| old.lines().filter(|l| *l != key).map(|l| format!("{l}\n")).collect());
}

fn change_recent(f: impl FnOnce(&str) -> String) {
    let Some(file) = recent_file() else { return };
    use std::io::{Read, Seek, Write};
    use std::os::windows::fs::OpenOptionsExt;
    // Два окна могут писать одновременно: второе подождёт.
    let open = || std::fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).share_mode(0).open(&file);
    let Some(mut h) = (0..20).find_map(|n| {
        if n > 0 {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        open().ok()
    }) else {
        return;
    };
    let mut old = String::new();
    let _ = h.read_to_string(&mut old);
    let new = f(&old);
    if new != old && h.rewind().is_ok() && h.set_len(0).is_ok() {
        let _ = h.write_all(new.as_bytes());
    }
}

fn with_recent(old: &str, new: &[PathBuf]) -> String {
    let mut v: Vec<String> = vec![];
    let new = new.iter().rev().map(|p| p.to_string_lossy().into_owned());
    for l in new.chain(old.lines().map(str::to_string)) {
        if !l.is_empty() && !l.contains('\n') && !v.contains(&l) {
            v.push(l);
        }
    }
    v.into_iter().take(RECENT).map(|l| l + "\n").collect()
}

pub fn forget_recent() {
    change_recent(|_| String::new());
    forget_queue();
}

/// Забывает недавние файлы и все места остановки; false, если не вышло.
pub fn forget() -> bool {
    forget_recent();
    history().is_some_and(|p| !p.exists() || std::fs::write(p, "").is_ok())
}

pub fn resume_at(p: &Path) -> Option<f64> {
    let s = std::fs::read_to_string(history()?).ok()?;
    let key = p.to_string_lossy();
    s.lines().find_map(|l| l.split_once('\t').filter(|x| x.1 == key)?.0.parse().ok())
}

pub fn set_resume(p: &Path, t: Option<f64>) {
    let Some(file) = history() else { return };
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let new = with_resume(&old, &p.to_string_lossy(), t);
    if new != old {
        put(&file, &new);
    }
}

fn with_resume(old: &str, key: &str, t: Option<f64>) -> String {
    let first = t.map(|t| format!("{t:.0}\t{key}"));
    let rest = old.lines().filter(|l| l.split_once('\t').is_some_and(|x| x.1 != key)).map(str::to_string);
    first.into_iter().chain(rest).take(100).map(|l| l + "\n").collect()
}

/// Следующая серия: имена совпадают до первого различия, а там номер на единицу больше.
pub fn is_next_episode(a: &Path, b: &Path) -> bool {
    let name = |p: &Path| p.file_stem().unwrap_or_default().to_string_lossy().to_lowercase().chars().collect::<Vec<_>>();
    let (a, b) = (name(a), name(b));
    let mut i = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    while i > 0 && a[i - 1].is_ascii_digit() {
        i -= 1;
    }
    let num = |v: &[char]| v[i..].iter().take_while(|c| c.is_ascii_digit()).take(9).collect::<String>().parse::<u64>().ok();
    matches!((num(&a), num(&b)), (Some(x), Some(y)) if y == x + 1)
}

/// Свободное имя для кадра: Изображения\\Blik\\Фильм 1-02-03.png.
pub fn shot_path(video: &Path, t: f64) -> Option<PathBuf> {
    picture(video, &time(t).replace(':', "-"), "png")
}

/// Свободное имя для контактного листа: Изображения\\Blik\\Фильм 4x5.jpg.
pub fn sheet_path(video: &Path) -> Option<PathBuf> {
    picture(video, "4x5", "jpg")
}

fn picture(video: &Path, tail: &str, ext: &str) -> Option<PathBuf> {
    let dir = unsafe {
        let s = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let p = PathBuf::from(HSTRING::from_wide(s.as_wide()).to_os_string());
        CoTaskMemFree(Some(s.0 as _));
        p.join("Blik")
    };
    std::fs::create_dir_all(&dir).ok()?;
    free(&dir, &format!("{} {tail}", video.file_stem()?.to_string_lossy()), ext)
}

/// Имя, которого в папке ещё нет.
pub fn free(dir: &Path, name: &str, ext: &str) -> Option<PathBuf> {
    let file = |n: u32| dir.join(if n == 1 { format!("{name}.{ext}") } else { format!("{name} ({n}).{ext}") });
    (1..1000).map(file).find(|p| !p.exists())
}

/// Отправляет файл в корзину. Там, где корзины нет, Windows сама спросит про удаление навсегда.
pub fn recycle(hwnd: windows::Win32::Foundation::HWND, p: &Path) -> bool {
    let mut from: Vec<u16> = HSTRING::from(p).to_vec();
    from.extend([0, 0]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd,
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() && !p.exists() }
}

/// Открывает Проводник с выделенным файлом.
pub fn reveal(p: &Path) {
    unsafe {
        let mut id = std::ptr::null_mut();
        if SHParseDisplayName(&HSTRING::from(p), None, &mut id, 0, None).is_ok() {
            let _ = SHOpenFolderAndSelectItems(id, None, 0);
            CoTaskMemFree(Some(id as _));
        }
    }
}

/// Набранные цифры как время: заполняются справа, «12345» это 1:23:45.
pub fn typed_time(s: &str) -> f64 {
    let n: u64 = s.parse().unwrap_or(0);
    (n / 10000 * 3600 + n / 100 % 100 * 60 + n % 100) as f64
}

/// Те же цифры на экране, пока их набирают.
pub fn typed_text(s: &str) -> String {
    let n: u64 = s.parse().unwrap_or(0);
    if n >= 10000 { format!("{}:{:02}:{:02}", n / 10000, n / 100 % 100, n % 100) } else { format!("{}:{:02}", n / 100, n % 100) }
}

pub fn time(t: f64) -> String {
    let s = t.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

/// Кладёт текст в буфер обмена.
pub fn to_clipboard(hwnd: windows::Win32::Foundation::HWND, s: &str) -> bool {
    use windows::Win32::Foundation::{GlobalFree, HANDLE};
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    let u: Vec<u16> = s.replace('\n', "\r\n").encode_utf16().chain([0]).collect();
    unsafe {
        if OpenClipboard(Some(hwnd)).is_err() {
            return false;
        }
        let ok = EmptyClipboard().is_ok()
            && GlobalAlloc(GMEM_MOVEABLE, u.len() * 2).is_ok_and(|m| {
                let p = GlobalLock(m) as *mut u16;
                if !p.is_null() {
                    p.copy_from_nonoverlapping(u.as_ptr(), u.len());
                    let _ = GlobalUnlock(m);
                }
                // 13: CF_UNICODETEXT. После удачи память принадлежит Windows.
                let ok = !p.is_null() && SetClipboardData(13, Some(HANDLE(m.0))).is_ok();
                if !ok {
                    let _ = GlobalFree(Some(m));
                }
                ok
            });
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn silent_disk_does_not_hold_us() {
        let t = std::time::Instant::now();
        assert_eq!(super::quick(50, || std::thread::sleep(std::time::Duration::from_millis(400))), None);
        assert!(t.elapsed().as_millis() < 300);
        assert_eq!(super::quick(1000, || 5), Some(5));
    }

    #[test]
    fn tells_files_apart() {
        let d = std::env::temp_dir().join(format!("blik-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.mp4");
        assert!(super::stamp(&f).is_none());
        assert!(super::trouble(&f).is_some_and(|t| !t.away));
        std::fs::write(&f, "").unwrap();
        assert!(super::trouble(&f).is_some());
        std::fs::write(&f, "один").unwrap();
        let one = super::stamp(&f);
        assert!(one.is_some() && super::stamp(&f) == one && super::trouble(&f).is_none());
        std::fs::write(&f, "другой").unwrap();
        assert!(super::stamp(&f) != one);
        std::fs::remove_dir_all(&d).unwrap();
        // Буква, к которой ничего не подключено.
        if let Some(c) = ('G'..='Z').rev().find(|c| !std::path::Path::new(&format!("{c}:\\")).exists()) {
            assert!(super::trouble(std::path::Path::new(&format!("{c}:\\a.mp4"))).is_some_and(|t| t.away));
        }
    }

    use super::*;
    #[test]
    fn kinds_and_time() {
        assert_eq!(kind(Path::new("a.MKV")), Some(Kind::Video));
        assert_eq!(kind(Path::new("a.b.HeIc")), Some(Kind::Image));
        assert_eq!(kind(Path::new("noext")), None);
        assert_eq!(time(59.9), "0:59");
        assert_eq!(time(3725.0), "1:02:05");
        let t = |s| (typed_text(s), typed_time(s));
        assert_eq!(t(""), ("0:00".into(), 0.0));
        assert_eq!(t("523"), ("5:23".into(), 323.0));
        assert_eq!(t("90"), ("0:90".into(), 90.0));
        assert_eq!(t("12345"), ("1:23:45".into(), 5025.0));
        let mut all = [IMAGE, VIDEO, AUDIO].concat();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n, "расширение повторяется");
    }
    #[test]
    fn keeps_settings() {
        let mut c = Config::parse("volume=0.5\nw=900\ncrop=2\nlang=99\nhide=-1\n");
        assert_eq!((c.volume, c.w, c.opts[settings::CROP]), (0.5, 900, 2));
        // Чужие и испорченные значения не принимаем.
        assert_eq!((c.opts[settings::LANG], c.opts[settings::HIDE]), (0, 1));
        c.opts[settings::RESUME] = 0;
        assert_eq!(Config::parse(&c.text()).opts, c.opts);
        assert_eq!(c.device, None);
        c.device = Some(("{0.0.0.00000000}.{ab-c}".into(), "Колонки (a=b)".into()));
        assert_eq!(Config::parse(&c.text()).device, c.device);
    }
    #[test]
    fn remembers_place() {
        let s = with_resume("", "C:\\a.mkv", Some(61.4));
        assert_eq!(s, "61\tC:\\a.mkv\n");
        let s = with_resume(&s, "C:\\b.mkv", Some(5.0));
        assert_eq!(with_resume(&s, "C:\\a.mkv", Some(70.0)), "70\tC:\\a.mkv\n5\tC:\\b.mkv\n");
        assert_eq!(with_resume(&s, "C:\\b.mkv", None), "61\tC:\\a.mkv\n");
    }
    #[test]
    fn reads_playlists() {
        let d = Path::new("C:\\m");
        let v = parse_playlist("\u{feff}#EXTM3U\r\n#EXTINF:1,x\r\na/b.mp3\r\nD:\\v\\c.mkv\r\nhttp://x/y.mp3\r\n..\\e.mp3\n", d);
        assert_eq!(v, ["C:\\m\\a\\b.mp3", "D:\\v\\c.mkv", "C:\\e.mp3"].map(PathBuf::from));
        let s = playlist_text(&v, d);
        assert_eq!(s, "#EXTM3U\na\\b.mp3\nD:\\v\\c.mkv\nC:\\e.mp3\n");
        assert_eq!(parse_playlist(&s, d), v);
        let odd = ["Episode1.mkv", "#02.mkv", " 3.mkv", "#a\\4.mkv", "\u{feff}5.mkv"].map(|n| d.join(n));
        let s = playlist_text(&odd, d);
        assert!(s.contains("\n.\\#02.mkv\n"));
        assert_eq!(parse_playlist(&s, d), odd);
        let g = gather(["C:\\x\\10.mp3", "C:\\x\\2.mp3", "C:\\x\\a.txt", "C:\\x\\2.mp3"].map(PathBuf::from).to_vec(), &[]);
        assert_eq!(g, (["C:\\x\\2.mp3", "C:\\x\\10.mp3"].map(PathBuf::from).to_vec(), false));
        // Предел общий для того, что уже есть, и того, что добавляют.
        let files = |a: usize, b: usize| (a..b).map(|n| PathBuf::from(format!("C:\\y\\{n}.mp3"))).collect::<Vec<_>>();
        let have = files(0, QUEUE - 3);
        assert_eq!(gather(files(QUEUE - 5, QUEUE), &have), (files(QUEUE - 3, QUEUE), false));
        assert_eq!(gather(files(QUEUE - 5, QUEUE + 9), &have), (files(QUEUE - 3, QUEUE), true));
        assert_eq!(gather(files(0, 9), &files(0, QUEUE)), (vec![], false));
    }
    #[test]
    fn keeps_marks() {
        let v = |x: &[(f64, &str)]| x.iter().map(|m| (m.0, m.1.to_string())).collect::<Vec<_>>();
        let s = with_marks("", "C:\\a.mkv", &v(&[(90.5, "Погоня\tтут"), (3.0, "")]));
        let s = with_marks(&s, "C:\\b.mkv", &v(&[(1.0, "x")]));
        assert_eq!(read_marks(&s, "C:\\a.mkv"), v(&[(3.0, ""), (90.5, "Погоня тут")]));
        let s = with_marks(&s, "C:\\a.mkv", &[]);
        assert_eq!((read_marks(&s, "C:\\a.mkv"), s.as_str()), (vec![], "1.00\tx\tC:\\b.mkv\n"));
        assert_eq!(read_marks("\nx\ty\tz\n-1\ta\tz\n5\tz", "z"), vec![]);
    }
    #[test]
    fn keeps_recent() {
        let p = |s: &str| PathBuf::from(s);
        let s = with_recent("", &[p("C:\\a.mkv"), p("C:\\b.mp3")]);
        assert_eq!(s, "C:\\b.mp3\nC:\\a.mkv\n");
        assert_eq!(with_recent(&s, &[p("C:\\a.mkv")]), "C:\\a.mkv\nC:\\b.mp3\n");
        let many: Vec<_> = (0..50).map(|n| p(&n.to_string())).collect();
        assert_eq!(with_recent(&s, &many).lines().count(), RECENT);
    }
    #[test]
    fn finds_next_episode() {
        let t = |a, b| is_next_episode(Path::new(a), Path::new(b));
        assert!(t("Show.S01E01.Pilot.mkv", "Show.S01E02.Cat.mkv"));
        assert!(t("Серия 9.mp4", "Серия 10.mp4"));
        assert!(t("Show S01E10.mkv", "Show S02E01.mkv"));
        assert!(!t("Show.S01E01.mkv", "Show.S01E03.mkv"));
        assert!(!t("Матрица.mkv", "Начало.mkv"));
        assert!(!t("a.mkv", "a.mkv"));
    }
    #[test]
    fn tiny_handles_small_art() {
        assert_eq!(tiny(1, 1, &[1, 2, 3, 255]).len(), 12 * 12 * 4);
        assert_eq!(&tiny(640, 480, &vec![9; 640 * 480 * 4])[..4], &[9, 9, 9, 255]);
    }
    #[test]
    fn keeps_profiles() {
        let mut c = Config::parse("language=en\nnight=1\nkey_mute=78\n");
        c.turn_profile(1);
        assert_eq!((c.profile, c.opts[settings::NIGHT]), (1, 1));
        c.opts[settings::NIGHT] = 0;
        c.opts[settings::EQ] = 7;
        c.opts[settings::MY + 11] = 3;
        let c2 = Config::parse(&c.text());
        assert_eq!((c2.profile, c2.opts, c2.others[0]), (1, c.opts, c.others[0]));
        let mut d = c2;
        d.turn_profile(-1);
        assert_eq!((d.profile, d.opts[settings::NIGHT], d.opts[settings::EQ]), (0, 1, 0));
        d.turn_profile(1);
        assert_eq!(d.opts, c.opts);
        // Перенос: своё окно и громкость остаются.
        let mut e = Config::parse("language=ja\nw=900\nvolume=0.3\n");
        assert!(!e.take("[x]\nhello=1\n") && !e.take(""));
        assert!(e.take(&c.portable()));
        assert_eq!((e.w, e.volume, e.opts, e.keys, e.lang.as_str()), (900, 0.3, c.opts, c.keys, "ja"));
        assert!(!c.portable().contains("volume=") && !c.portable().contains("device="));
        let bad = Config::parse("language=en\nprofile=99\nprofile2=night:9,zz:1,:,eq1\neq1=6\neq5=4\nprofile9=night:1\n");
        assert_eq!((bad.profile, bad.others[1]), (2, Some(settings::defaults())));
        // Эквалайзер прежних версий стал своим набором.
        assert_eq!(settings::curve(&bad.opts), [18, 18, 12, 12, 12, 12, 12, 12, 12, 12]);
    }
    #[test]
    fn explains_trouble() {
        use std::os::windows::fs::OpenOptionsExt;
        let p = std::env::temp_dir().join(format!("blik-trouble-{}.mp4", std::process::id()));
        // Язык тестов не задан: сравниваем с самими строками.
        let t = |id| Some(crate::lang::tr(id).to_string());
        assert_eq!(trouble(&p).map(|t| t.why), t("e_missing"));
        std::fs::write(&p, "").unwrap();
        assert_eq!(trouble(&p).map(|t| t.why), t("e_empty"));
        std::fs::write(&p, "x").unwrap();
        assert_eq!(trouble(&p).map(|t| t.why), None);
        let busy = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        assert_eq!(trouble(&p).map(|t| t.why), t("e_busy"));
        drop(busy);
        std::fs::remove_file(&p).unwrap();
        // Буква без диска.
        if let Some(d) = ('G'..='Z').rev().map(|c| PathBuf::from(format!("{c}:\\"))).find(|d| !d.exists()) {
            let s = trouble(&d.join("a.mp4")).unwrap().why;
            assert!(s.contains(&d.display().to_string()[..2]) && !s.contains('\\'), "{s}");
        }
        assert!(plain_photo(Path::new("a.JPG")) && !plain_photo(Path::new("a.jxl")));
    }
    #[test]
    fn knows_who_wrote_settings() {
        assert_eq!(made_by("volume=1\nw=5\n"), None);
        assert_eq!(made_by("version=0.9.1\r\nw=5\n"), Some("0.9.1"));
        assert_eq!(made_by(&Config::parse("").text()), Some(env!("CARGO_PKG_VERSION")));
    }
}
