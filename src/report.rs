//! Сведения для разбора неполадок: что умеет эта Windows и последние сбои.
//! Всё остаётся на компьютере: отчёт попадает только в буфер обмена, журнал лежит рядом с blik.exe.
//! Имён и папок файлов здесь нет.

use std::io::Write;
use std::path::PathBuf;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Diagnostics::Debug::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::*;

/// Больше журнал не растёт: старое выбрасываем.
const LOG: u64 = 32 * 1024;

fn log_file() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.with_file_name("blik-errors.txt"))
}

/// Дописывает строку в журнал сбоев.
pub fn log(s: &str) {
    let Some(p) = log_file() else { return };
    if p.metadata().is_ok_and(|m| m.len() > LOG)
        && let Ok(old) = std::fs::read_to_string(&p)
    {
        let _ = std::fs::write(&p, newest(&old, LOG as usize / 2));
    }
    let t = unsafe { GetLocalTime() };
    let when = format!("{}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{when}  {}  {}", env!("CARGO_PKG_VERSION"), s.replace(['\r', '\n'], " "));
    }
}

/// Последние целые строки, не длиннее max байтов.
fn newest(s: &str, max: usize) -> &str {
    let from = s.len().saturating_sub(max);
    if from == 0 {
        return s;
    }
    s.as_bytes()[from..].iter().position(|b| *b == b'\n').map_or("", |i| &s[from + i + 1..])
}

/// Записывает в журнал ошибки самой программы и падения чужих библиотек внутри неё.
pub fn watch() {
    let old = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |i| {
        let what = i.payload().downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| i.payload().downcast_ref::<String>().cloned()).unwrap_or_default();
        let place = i.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        // Сообщение бывает с именем файла: оставляем только начало.
        log(&format!("panic at {place}: {}", what.chars().take(120).collect::<String>()));
        old(i);
    }));
    unsafe { SetUnhandledExceptionFilter(Some(crash)) };
}

unsafe extern "system" fn crash(e: *const EXCEPTION_POINTERS) -> i32 {
    unsafe {
        if let Some(r) = e.as_ref().and_then(|e| e.ExceptionRecord.as_ref()) {
            let at = r.ExceptionAddress as usize;
            let mut m = HMODULE::default();
            let _ = GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT, PCWSTR(at as _), &mut m);
            let mut n = [0u16; 260];
            let k = GetModuleFileNameW(Some(m), &mut n) as usize;
            let name = String::from_utf16_lossy(&n[..k]);
            log(&format!("crash {:#x} in {}+{:#x}", r.ExceptionCode.0, name.rsplit('\\').next().unwrap_or("?"), at.wrapping_sub(m.0 as usize)));
        }
    }
    // Дальше как обычно: Windows закроет программу.
    0
}

/// Умеет ли Windows разбирать этот формат сама.
fn knows(kind: GUID, major: GUID, sub: GUID) -> bool {
    unsafe {
        let t = MFT_REGISTER_TYPE_INFO { guidMajorType: major, guidSubtype: sub };
        let (mut p, mut n) = (std::ptr::null_mut(), 0);
        if MFTEnumEx(kind, MFT_ENUM_FLAG_ALL, Some(&t), None, &mut p, &mut n).is_err() || p.is_null() {
            return false;
        }
        // Бывает, что декодер записан в системе, но самого его нет: пробуем запустить.
        let mut works = false;
        for i in 0..n as usize {
            if let Some(a) = std::ptr::read(p.add(i)) {
                works = works || a.ActivateObject::<IMFTransform>().is_ok();
                let _ = a.ShutdownObject();
            }
        }
        CoTaskMemFree(Some(p as _));
        works
    }
}

fn windows_name() -> String {
    let get = |k: PCWSTR| unsafe {
        let mut b = [0u16; 128];
        let mut n = size_of_val(&b) as u32;
        let path = w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
        let ok = RegGetValueW(HKEY_LOCAL_MACHINE, path, k, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)).is_ok();
        if ok { String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]) } else { "?".into() }
    };
    format!("{} (build {})", get(w!("DisplayVersion")), get(w!("CurrentBuild")))
}

fn cards() -> Vec<String> {
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return vec![] };
        (0..8)
            .map_while(|i| f.EnumAdapters1(i).ok())
            .filter_map(|a| a.GetDesc1().ok())
            .filter(|d| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
            .map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').trim().to_string())
            .collect()
    }
}

/// Отчёт для сообщения о неполадке; по-английски, чтобы его понял любой.
pub fn text() -> String {
    let (v, a) = (MFMediaType_Video, MFMediaType_Audio);
    let video = [("H.264", MFVideoFormat_H264), ("HEVC", MFVideoFormat_HEVC), ("VP9", MFVideoFormat_VP90), ("AV1", MFVideoFormat_AV1), ("MPEG-2", MFVideoFormat_MPEG2), ("MPEG-4", MFVideoFormat_MP4V)];
    let audio = [("AAC", MFAudioFormat_AAC), ("MP3", MFAudioFormat_MP3), ("FLAC", MFAudioFormat_FLAC), ("Opus", MFAudioFormat_Opus), ("AC3", MFAudioFormat_Dolby_AC3), ("E-AC3", MFAudioFormat_Dolby_DDPlus), ("DTS", MFAudioFormat_DTS)];
    let list = |kind, major, all: &[(&str, GUID)]| all.iter().map(|(n, g)| format!("{n} {}", if knows(kind, major, *g) { "yes" } else { "no" })).collect::<Vec<_>>().join(", ");
    let log = log_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    let mut last: Vec<&str> = log.lines().rev().take(20).collect();
    last.reverse();
    format!(
        "Blik {}\nWindows {}\nVideo card: {}\nWindows video: {}\nWindows audio: {}\nFFmpeg: {}\nRecent errors: {}\n{}",
        env!("CARGO_PKG_VERSION"),
        windows_name(),
        cards().join("; "),
        list(MFT_CATEGORY_VIDEO_DECODER, v, &video),
        list(MFT_CATEGORY_AUDIO_DECODER, a, &audio),
        crate::ff::version().unwrap_or("not found".into()),
        if last.is_empty() { "none" } else { "" },
        last.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn log_stays_short() {
        assert_eq!(newest("a\nb\n", 99), "a\nb\n");
        assert_eq!(newest("первая\nвторая\n", 16), "вторая\n");
        assert_eq!(newest("одна длинная строка", 5), "");
    }
    #[test]
    fn report_has_no_paths() {
        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE).unwrap() };
        let s = text();
        println!("{s}");
        assert!(s.contains("H.264 yes") && !s.contains(":\\"), "{s}");
    }
}
