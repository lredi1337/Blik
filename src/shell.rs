//! Связь с Windows: кнопки на панели задач, системная панель медиа, список недавних
//! по правой кнопке на значке. Всё это подключается, только когда что-то играет.

use crate::lang::tr;
use std::path::{Path, PathBuf};
use windows::Foundation::TypedEventHandler;
use windows::Media::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

/// Номера кнопок на панели задач и команд системной панели.
pub const PREV: usize = 1;
pub const PLAY: usize = 2;
pub const NEXT: usize = 3;
pub const PAUSE: usize = 4;
pub const STOP: usize = 5;

pub struct Shell {
    hwnd: HWND,
    bar: Option<ITaskbarList3>,
    icons: [HICON; 4],
    panel: Option<SystemMediaTransportControls>,
    /// Что показано: играет ли и имя.
    shown: Option<(bool, String)>,
}

/// Значок из системного шрифта: своих картинок ради трёх кнопок не держим.
fn glyph(c: char, size: i32) -> HICON {
    unsafe {
        let dc = CreateCompatibleDC(None);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut px = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut px, None, 0) else {
            let _ = DeleteDC(dc);
            return HICON::default();
        };
        let old = SelectObject(dc, bmp.into());
        let mut face = [0u16; 32];
        face.iter_mut().zip("Segoe MDL2 Assets".encode_utf16()).for_each(|(a, b)| *a = b);
        let f = CreateFontIndirectW(&LOGFONTW { lfHeight: -size * 3 / 4, lfQuality: ANTIALIASED_QUALITY, lfFaceName: face, ..Default::default() });
        let of = SelectObject(dc, f.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0xffffff));
        let mut r = RECT { right: size, bottom: size, ..Default::default() };
        let mut b = [0u16; 2];
        DrawTextW(dc, c.encode_utf16(&mut b), &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        let _ = GdiFlush();
        // Яркость буквы становится прозрачностью белого значка.
        for p in std::slice::from_raw_parts_mut(px as *mut u32, (size * size) as usize) {
            let v = *p & 0xff;
            *p = v << 24 | v << 16 | v << 8 | v;
        }
        SelectObject(dc, of);
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        let mask = CreateBitmap(size, size, 1, 1, None);
        let i = CreateIconIndirect(&ICONINFO { fIcon: true.into(), hbmMask: mask, hbmColor: bmp, ..Default::default() });
        let _ = DeleteObject(mask.into());
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        i.unwrap_or_default()
    }
}

impl Shell {
    pub fn new(hwnd: HWND, panel: bool) -> Shell {
        unsafe {
            let bar: Option<ITaskbarList3> = CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER).ok();
            let size = GetSystemMetrics(SM_CXSMICON);
            let icons = ['\u{E892}', '\u{E768}', '\u{E769}', '\u{E893}'].map(|c| glyph(c, size));
            let mut s = Shell { hwnd, bar, icons, panel: None, shown: None };
            if let Some(b) = &s.bar
                && b.HrInit().and_then(|_| b.ThumbBarAddButtons(hwnd, &s.buttons(false))).is_err()
            {
                s.bar = None;
            }
            if panel {
                s.panel = controls(hwnd).ok();
            }
            s
        }
    }

    fn buttons(&self, playing: bool) -> [THUMBBUTTON; 3] {
        let b = |id: usize, icon: HICON, tip: &str| {
            let mut t = [0u16; 260];
            t.iter_mut().zip(tip.encode_utf16().take(259)).for_each(|(a, b)| *a = b);
            THUMBBUTTON { dwMask: THB_ICON | THB_TOOLTIP | THB_FLAGS, iId: id as u32, hIcon: icon, szTip: t, dwFlags: THBF_ENABLED, ..Default::default() }
        };
        [b(PREV, self.icons[0], tr("k_prev")), b(PLAY, self.icons[if playing { 2 } else { 1 }], tr("k_pause")), b(NEXT, self.icons[3], tr("k_next"))]
    }

    /// Показывает, что играет; одно и то же второй раз не отправляет.
    pub fn show(&mut self, playing: bool, title: &str, artist: &str, video: bool) {
        let now = (playing, format!("{title}\n{artist}"));
        if self.shown.as_ref() == Some(&now) {
            return;
        }
        if let Some(b) = self.bar.as_ref().filter(|_| self.shown.as_ref().is_none_or(|s| s.0 != playing)) {
            unsafe {
                let _ = b.ThumbBarUpdateButtons(self.hwnd, &self.buttons(playing));
            }
        }
        if let Some(c) = &self.panel {
            let _ = c.SetPlaybackStatus(if playing { MediaPlaybackStatus::Playing } else { MediaPlaybackStatus::Paused });
            if self.shown.as_ref().is_none_or(|s| s.1 != now.1) {
                let _ = describe(c, title, artist, video);
            }
        }
        self.shown = Some(now);
    }
}

fn describe(c: &SystemMediaTransportControls, title: &str, artist: &str, video: bool) -> Result<()> {
    let d = c.DisplayUpdater()?;
    d.ClearAll()?;
    if video {
        d.SetType(MediaPlaybackType::Video)?;
        d.VideoProperties()?.SetTitle(&HSTRING::from(title))?;
    } else {
        d.SetType(MediaPlaybackType::Music)?;
        d.MusicProperties()?.SetTitle(&HSTRING::from(title))?;
        d.MusicProperties()?.SetArtist(&HSTRING::from(artist))?;
    }
    d.Update()
}

fn controls(hwnd: HWND) -> Result<SystemMediaTransportControls> {
    let i: ISystemMediaTransportControlsInterop = factory::<SystemMediaTransportControls, _>()?;
    let c: SystemMediaTransportControls = unsafe { i.GetForWindow(hwnd)? };
    c.SetIsEnabled(true)?;
    c.SetIsPlayEnabled(true)?;
    c.SetIsPauseEnabled(true)?;
    c.SetIsNextEnabled(true)?;
    c.SetIsPreviousEnabled(true)?;
    let to = hwnd.0 as isize;
    // Приходит из чужого потока: окну только сообщаем.
    c.ButtonPressed(&TypedEventHandler::<SystemMediaTransportControls, SystemMediaTransportControlsButtonPressedEventArgs>::new(move |_, a| {
        let b = match a.ok()?.Button()? {
            SystemMediaTransportControlsButton::Play => PLAY,
            SystemMediaTransportControlsButton::Pause => PAUSE,
            SystemMediaTransportControlsButton::Stop => STOP,
            SystemMediaTransportControlsButton::Next => NEXT,
            SystemMediaTransportControlsButton::Previous => PREV,
            _ => return Ok(()),
        };
        unsafe { PostMessageW(Some(HWND(to as _)), crate::WM_PANEL, WPARAM(b), LPARAM(0)) }
    }))?;
    Ok(c)
}

impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            if let Some(c) = &self.panel {
                let _ = c.SetIsEnabled(false);
            }
            for i in self.icons {
                let _ = DestroyIcon(i);
            }
        }
    }
}

static JOB: std::sync::Mutex<Option<std::thread::JoinHandle<()>>> = std::sync::Mutex::new(None);

/// Обновляет список недавних в отдельном потоке.
pub fn update_jumps() {
    finish();
    let t = std::thread::spawn(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let v: Vec<PathBuf> = crate::files::recent().into_iter().map(|r| r.0).take(10).collect();
        let _ = jump_list(&v);
        CoUninitialize();
    });
    *JOB.lock().unwrap() = Some(t);
}

/// Дожидается записи списка перед выходом.
pub fn finish() {
    if let Some(t) = JOB.lock().unwrap().take() {
        let _ = t.join();
    }
}

/// Недавние файлы в меню значка на панели задач; пустой список убирает их оттуда.
fn jump_list(files: &[PathBuf]) -> Result<()> {
    unsafe {
        let list: ICustomDestinationList = CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER)?;
        if files.is_empty() {
            return list.DeleteList(None);
        }
        let mut room = 0;
        let gone: IObjectArray = list.BeginList(&mut room)?;
        // Убранное человеком из списка вернуть нельзя: Windows отвергнет всю группу.
        let mut banned = vec![];
        for i in 0..gone.GetCount()? {
            if let Ok(l) = gone.GetAt::<IShellLinkW>(i) {
                let mut b = [0u16; 1100];
                if l.GetArguments(&mut b).is_ok() {
                    banned.push(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]));
                }
            }
        }
        let all: IObjectCollection = CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER)?;
        for f in files.iter().filter(|f| !banned.contains(&arg(f))).take(room as usize) {
            all.AddObject(&link(f)?)?;
        }
        if all.GetCount()? > 0 {
            list.AppendCategory(&HSTRING::from(tr("recents")), &all)?;
        }
        list.CommitList()
    }
}

fn arg(f: &Path) -> String {
    format!("\"{}\"", f.display())
}

unsafe fn link(f: &Path) -> Result<IShellLinkW> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let exe = std::env::current_exe().map_err(|_| Error::from_thread())?;
        l.SetPath(&HSTRING::from(exe.as_path()))?;
        l.SetArguments(&HSTRING::from(arg(f)))?;
        // Значки те же, что у файлов в Проводнике.
        let icon = match crate::files::kind(f) {
            Some(crate::files::Kind::Image) => 3,
            Some(crate::files::Kind::Audio) => 4,
            _ => 2,
        };
        l.SetIconLocation(&HSTRING::from(exe.as_path()), -icon)?;
        let p: IPropertyStore = l.cast()?;
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        p.SetValue(&windows::Win32::Storage::EnhancedStorage::PKEY_Title, &StructuredStorage::PROPVARIANT::from(&*name))?;
        p.Commit()?;
        Ok(l)
    }
}
