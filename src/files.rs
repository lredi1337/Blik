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
    let room = QUEUE.saturating_sub(have.len());
    let mut seen: std::collections::HashSet<PathBuf> = have.iter().cloned().collect();
    let mut v = vec![];
    for p in from {
        let part = if is_playlist(&p) {
            // Порядок в плейлисте задал человек.
            std::fs::read(&p).map(|b| parse_playlist(&crate::subs::decode(&b), p.parent().unwrap_or(Path::new("")))).unwrap_or_default()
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
}

pub fn tags(p: &Path) -> Tags {
    let mut t = Tags::default();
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
}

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
        let mut c = Config { volume: 0.8, w: 1100, h: 680, max: false, lang: String::new(), fresh: false, opts: settings::defaults(), keys: keys::defaults(), opened: (0, 0), device: None };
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
            let Ok(n) = v.trim().parse::<f32>() else { continue };
            match k.trim() {
                "volume" => c.volume = n.clamp(0.0, 1.0),
                "w" => c.w = n.clamp(440.0, 8000.0) as i32,
                "h" => c.h = n.clamp(320.0, 8000.0) as i32,
                "max" => c.max = n != 0.0,
                "opened" => c.opened.0 = n as u32,
                "opened_ffmpeg" => c.opened.1 = n as u32,
                k => {
                    if let Some(i) = settings::OPTS.iter().position(|o| o.key == k)
                        && n >= 0.0
                        && n < settings::OPTS[i].count() as f32
                    {
                        c.opts[i] = n as u8;
                    }
                }
            }
        }
        c
    }
    pub fn save(&self) {
        if let Some(p) = Self::path() {
            let _ = std::fs::write(p, self.text());
        }
    }
    fn text(&self) -> String {
        let mut s = format!("volume={}\nw={}\nh={}\nmax={}\n", self.volume, self.w, self.h, self.max as u8);
        s += &format!("language={}\n", self.lang);
        s += &format!("opened={}\nopened_ffmpeg={}\n", self.opened.0, self.opened.1);
        if let Some((id, name)) = &self.device {
            s += &format!("device={id}\t{name}\n");
        }
        for (o, v) in settings::OPTS.iter().zip(self.opts) {
            s += &format!("{}={v}\n", o.key);
        }
        for (b, k) in keys::BINDS.iter().zip(self.keys).filter(|(b, k)| b.def != *k) {
            s += &format!("key_{}={k}\n", b.id);
        }
        s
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
        let _ = std::fs::write(file, new);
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
    let dir = unsafe {
        let s = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let p = PathBuf::from(HSTRING::from_wide(s.as_wide()).to_os_string());
        CoTaskMemFree(Some(s.0 as _));
        p.join("Blik")
    };
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("{} {}", video.file_stem()?.to_string_lossy(), time(t).replace(':', "-"));
    let file = |n: u32| dir.join(if n == 1 { format!("{name}.png") } else { format!("{name} ({n}).png") });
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

#[cfg(test)]
mod tests {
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
}
