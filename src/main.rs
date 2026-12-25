#![windows_subsystem = "windows"]

mod app;
mod ass;
mod assdraw;
mod bits;
mod boost;
mod cut;
mod dark;
mod demux;
mod ff;
mod files;
mod fx;
mod gapless;
mod gfx;
mod gpu;
mod h264;
mod hard;
mod hevc;
mod image;
mod keys;
mod lang;
mod mf;
mod mkv;
mod mp4;
#[cfg(test)]
mod noise;
mod register;
mod report;
mod screen;
mod settings;
mod sheet;
mod shell;
mod sound;
mod subs;
mod look;
mod own;
mod pics;
mod pcm;
mod ui;
mod yuv;

use crate::lang::{tr, trf};
use app::{Act, App, Cursor, after::Wish};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::StationsAndDesktops::*;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentThreadId};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

pub const WM_MF: u32 = WM_APP + 1;
pub const WM_FF: u32 = WM_APP + 2;
pub const WM_WAKE: u32 = WM_APP + 3;
pub const WM_SOUND: u32 = WM_APP + 4;
pub const WM_PANEL: u32 = WM_APP + 5;

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    /// Меняем рамку окна: промежуточный размер не рисуем.
    static REFRAME: Cell<bool> = const { Cell::new(false) };
}

fn main() {
    // Нет диска в приводе: ошибку покажем сами, без системного окна.
    unsafe { windows::Win32::System::Diagnostics::Debug::SetErrorMode(windows::Win32::System::Diagnostics::Debug::SEM_FAILCRITICALERRORS) };
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let cfg = files::Config::load();
    lang::set(if cfg.fresh { "en" } else { &cfg.lang });
    if let Some(a) = args.first().and_then(|a| a.to_str())
        && matches!(a, "--register" | "--unregister")
    {
        register::run(a == "--register");
        return;
    }
    let mut wish = Wish::default();
    let mut plain = false;
    let mut asks: Vec<std::ffi::OsString> = vec![];
    let args: Vec<std::ffi::OsString> = args
        .into_iter()
        .filter(|a| {
            // После «--» идут только файлы, даже если их имена начинаются с дефисов.
            plain |= a == "--";
            let ask = !plain && a.to_str().is_some_and(|s| wish.add(s));
            if ask {
                asks.push(a.clone());
            }
            // Незнакомая команда (из другой версии) не файл: пропускаем её.
            let odd = !plain && !ask && a.to_string_lossy().starts_with("--") && !std::path::Path::new(a).exists();
            !ask && !odd && a != "--"
        })
        .collect();
    let files: Vec<PathBuf> = args.iter().filter(|a| !a.is_empty()).map(PathBuf::from).map(|f| std::path::absolute(&f).unwrap_or(f)).collect();
    // Каждый файл в своём окне: только сообщаем о себе, файл не отдаём.
    let one = cfg.opts[settings::ONE_WINDOW] == 1 && !wish.new;
    if hand_over(if one { &files } else { &[] }, &asks) {
        return;
    }
    report::watch();
    let r = run(files, wish);
    shell::finish();
    if let Err(e) = r {
        unsafe {
            MessageBoxW(None, &HSTRING::from(trf("e_start", &[&e])), w!("Blik"), MB_ICONERROR);
        }
    }
}

static TASKBAR: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

/// Метка нашего сообщения WM_COPYDATA с путём к файлу.
const OPEN: usize = 0x426c_696b;

/// У каждого рабочего стола Windows своё имя: окна на чужом столе не видно, и ждать его незачем.
fn mutex_name() -> HSTRING {
    let mut n = [0u16; 64];
    let desk = unsafe {
        GetThreadDesktop(GetCurrentThreadId()).and_then(|d| GetUserObjectInformationW(HANDLE(d.0), UOI_NAME, Some(n.as_mut_ptr() as _), 128, None)).map(|_| PCWSTR(n.as_ptr()).to_string().unwrap_or_default()).unwrap_or_default()
    };
    // На обычном столе имя прежнее: так окно узнают и другие версии.
    if desk.is_empty() || desk == "Default" { h!("Local\\BlikPlayer").clone() } else { format!("Local\\BlikPlayer-{desk}").into() }
}

/// Отдаёт файлы уже открытому окну Blik; false: такого нет, открываем своё.
/// Запуск без файла всегда даёт новое окно.
fn hand_over(files: &[PathBuf], asks: &[std::ffi::OsString]) -> bool {
    let start = std::time::Instant::now();
    loop {
        unsafe {
            // Мьютекс живёт до конца процесса, по нему и видно, что плеер запущен.
            let Ok(m) = CreateMutexW(None, false, &mutex_name()) else { return false };
            if GetLastError() != ERROR_ALREADY_EXISTS {
                return false;
            }
            if files.is_empty() {
                return false;
            }
            if let Ok(hwnd) = FindWindowW(w!("BlikWindow"), None) {
                let mut pid = 0;
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
                let _ = AllowSetForegroundWindow(pid);
                let s: Vec<u16> = asks.iter().map(|a| HSTRING::from(a.as_os_str())).chain(files.iter().map(|f| HSTRING::from(f.as_path()))).flat_map(|f| f.to_vec().into_iter().chain([10])).collect();
                let d = COPYDATASTRUCT { dwData: OPEN, cbData: s.len() as u32 * 2, lpData: s.as_ptr() as _ };
                let mut done = 0;
                SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&d as *const _ as isize), SMTO_ABORTIFHUNG, 3000, Some(&mut done));
                if done == 1 {
                    return true;
                }
            }
            // То окно ещё открывается или уже закрывается: отпускаем и пробуем снова.
            if start.elapsed().as_secs() >= 3 {
                return false;
            }
            let _ = CloseHandle(m);
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}

fn run(files: Vec<PathBuf>, wish: Wish) -> Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).ok()?;
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: inst,
            hIcon: LoadIconW(Some(inst), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0),
            lpszClassName: w!("BlikWindow"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let cfg = files::Config::load();
        let dpi = GetDpiForSystem() as i32;
        let px = |v: i32| v * dpi / 96;
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            wc.lpszClassName,
            w!("Blik"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            px(cfg.w),
            px(cfg.h),
            None,
            None,
            Some(inst),
            None,
        )?;
        let on = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        // До первого готового кадра окно скрыто: иначе видно, как фото прыгает
        // из маленького окна в развёрнутое.
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &on as *const _ as _, 4);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &on as *const _ as _, 4);
        // Применить WM_NCCALCSIZE до создания swapchain.
        SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        let _ = ShowWindow(hwnd, if cfg.max { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc)?;
        let mut app = App::new(hwnd, rc.right as u32, rc.bottom as u32, GetDpiForWindow(hwnd) as f32, &cfg, files.first().filter(|_| !cfg.fresh).map(|f| f.as_path()))?;
        if wish != Wish::default() {
            app.grant(wish, files.first().map(|f| f.as_path()));
        }
        if cfg.fresh {
            app.welcome(files);
        } else if files.is_empty() {
            app.load_recent();
        } else {
            app.open_many(files);
        }
        app.wait_photo();
        app.resized(rc.right as u32, rc.bottom as u32, IsZoomed(hwnd).as_bool());
        APP.with(|a| *a.borrow_mut() = Some(app));
        DragAcceptFiles(hwnd, true);
        with(hwnd, |_| ());
        // Кадр должен дойти до экрана раньше, чем окно станет видимым.
        let _ = DwmFlush();
        let off = BOOL(0);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CLOAK, &off as *const _ as _, 4);
        let _ = DwmFlush();
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &off as *const _ as _, 4);
        std::thread::spawn(register::refresh_icons);
        with(hwnd, |a| a.burst = std::time::Instant::now());

        let mut m = MSG::default();
        loop {
            // Без анимации поток спит в GetMessage и не тратит процессор.
            let dirty = APP.with(|a| a.borrow().as_ref().is_some_and(|a| a.dirty)) && !IsIconic(hwnd).as_bool();
            if !dirty {
                if !GetMessageW(&mut m, None, 0, 0).as_bool() {
                    break;
                }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                if m.message == WM_QUIT {
                    APP.with(|a| a.take());
                    return Ok(());
                }
                let _ = TranslateMessage(&m);
                DispatchMessageW(&m);
            }
            if !IsIconic(hwnd).as_bool() {
                APP.with(|a| {
                    if let Some(a) = a.borrow_mut().as_mut()
                        && a.dirty
                    {
                        a.render();
                    }
                });
            }
        }
        APP.with(|a| a.take());
        Ok(())
    }
}

/// Действия над окном порождают вложенные сообщения, поэтому идут после
/// освобождения состояния.
fn perform(hwnd: HWND, acts: Vec<Act>) {
    for act in acts {
        unsafe {
            match act {
                Act::Minimize => {
                    let _ = ShowWindow(hwnd, SW_MINIMIZE);
                }
                Act::Maximize => {
                    let _ = ShowWindow(hwnd, if IsZoomed(hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                }
                Act::Close => {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                Act::Fullscreen(on) => fullscreen(hwnd, on),
                Act::Title(t) => {
                    let _ = SetWindowTextW(hwnd, &HSTRING::from(t));
                }
                Act::Top(on) => {
                    let z = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
                    let _ = SetWindowPos(hwnd, Some(z), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                }
                Act::Reveal(p) => files::reveal(&p),
                Act::Register => register::run(true),
                Act::Recycle { path, next } => {
                    let ok = files::recycle(hwnd, &path);
                    with(hwnd, |a| a.recycled(&path, next, ok));
                }
                Act::OpenDialog { add } => {
                    let v = open_dialog(hwnd, None);
                    if !v.is_empty() {
                        with(hwnd, |a| if add { a.append(v) } else { a.open_many(v) });
                    }
                }
                Act::Update => {
                    let page = concat!(env!("CARGO_PKG_REPOSITORY"), "/releases/latest");
                    ShellExecuteW(Some(hwnd), w!("open"), &HSTRING::from(page), None, None, SW_SHOWNORMAL);
                }
                Act::SaveSet => {
                    if let Some(p) = save_dialog(hwnd, tr("settings"), "Blik settings", w!("*.ini"), w!("ini")) {
                        with(hwnd, |a| a.export(&p));
                    }
                }
                Act::LoadSet => {
                    if let Some(p) = open_dialog(hwnd, Some((tr("settings"), "*.ini"))).pop() {
                        with(hwnd, |a| a.import(&p));
                    }
                }
                Act::Screen => {
                    if !next_screen(hwnd) {
                        with(hwnd, |a| a.one_screen());
                    }
                }
                Act::Power { off: true } => {
                    let dir = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default();
                    use std::os::windows::process::CommandExt;
                    let _ = std::process::Command::new(dir.join("System32").join("shutdown.exe")).args(["/s", "/t", "0"]).creation_flags(0x0800_0000).spawn();
                }
                Act::Power { off: false } => {
                    // Отвечает, только когда компьютер проснётся: окно держать нельзя.
                    std::thread::spawn(|| windows::Win32::System::Power::SetSuspendState(0, 0, 0));
                }
                Act::SaveList => {
                    if let Some(p) = save_dialog(hwnd, tr("playlist"), tr("playlist"), w!("*.m3u8"), w!("m3u8")) {
                        with(hwnd, |a| a.save_list(&p));
                    }
                }
            }
        }
    }
}

fn item_path(i: IShellItem) -> Result<PathBuf> {
    unsafe {
        let s = i.GetDisplayName(SIGDN_FILESYSPATH)?;
        let p = PathBuf::from(HSTRING::from_wide(s.as_wide()).to_os_string());
        CoTaskMemFree(Some(s.0 as _));
        Ok(p)
    }
}

fn save_dialog(hwnd: HWND, kind: &str, file: &str, spec: PCWSTR, ext: PCWSTR) -> Option<PathBuf> {
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let name = HSTRING::from(kind);
        d.SetFileTypes(&[Common::COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: spec }]).ok()?;
        d.SetDefaultExtension(ext).ok()?;
        d.SetFileName(&HSTRING::from(file)).ok()?;
        d.Show(Some(hwnd)).ok()?;
        item_path(d.GetResult().ok()?).ok()
    }
}

fn open_dialog(hwnd: HWND, only: Option<(&str, &str)>) -> Vec<PathBuf> {
    let pick = || unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let pat = HSTRING::from(only.map_or_else(files::pattern, |o| o.1.into()));
        let (ours, all) = (HSTRING::from(only.map_or(tr("types"), |o| o.0)), HSTRING::from(tr("all_files")));
        let types = [
            Common::COMDLG_FILTERSPEC { pszName: PCWSTR(ours.as_ptr()), pszSpec: PCWSTR(pat.as_ptr()) },
            Common::COMDLG_FILTERSPEC { pszName: PCWSTR(all.as_ptr()), pszSpec: w!("*.*") },
        ];
        d.SetFileTypes(&types)?;
        d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT | FOS_FORCEFILESYSTEM)?;
        d.Show(Some(hwnd))?;
        let all = d.GetResults()?;
        (0..all.GetCount()?).map(|n| item_path(all.GetItemAt(n)?)).collect::<Result<Vec<_>>>()
    };
    pick().unwrap_or_default()
}

/// Все мониторы слева направо.
fn screens() -> Vec<(HMONITOR, RECT, RECT)> {
    unsafe extern "system" fn add(m: HMONITOR, _: HDC, _: *mut RECT, to: LPARAM) -> BOOL {
        unsafe {
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut mi).as_bool() {
                (*(to.0 as *mut Vec<(HMONITOR, RECT, RECT)>)).push((m, mi.rcMonitor, mi.rcWork));
            }
        }
        BOOL(1)
    }
    let mut v: Vec<(HMONITOR, RECT, RECT)> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(add), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|m| (m.1.left, m.1.top));
    v
}

/// То же место относительно другого монитора; окно остаётся целиком на нём.
fn moved(r: RECT, from: RECT, to: RECT) -> RECT {
    let (w, h) = ((r.right - r.left).min(to.right - to.left), (r.bottom - r.top).min(to.bottom - to.top));
    let x = (to.left + r.left - from.left).clamp(to.left, to.right - w);
    let y = (to.top + r.top - from.top).clamp(to.top, to.bottom - h);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Переносит окно на следующий монитор; false: монитор один.
fn next_screen(hwnd: HWND) -> bool {
    let all = screens();
    unsafe {
        let now = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let Some(i) = all.iter().position(|m| m.0 == now).filter(|_| all.len() > 1) else { return false };
        let (from, to) = (all[i], all[(i + 1) % all.len()]);
        let place = |r: RECT| {
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
        };
        if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0 {
            // Во весь экран: и вернуться потом надо на новый монитор.
            SAVED.with(|s| *s.borrow_mut() = moved(*s.borrow(), from.2, to.2));
            place(to.1);
        } else {
            let max = IsZoomed(hwnd).as_bool();
            if max {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let mut r = RECT::default();
            let _ = GetWindowRect(hwnd, &mut r);
            place(moved(r, from.2, to.2));
            if max {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
        }
    }
    true
}

thread_local! {
    /// Место окна до перехода на весь экран.
    static SAVED: RefCell<RECT> = RefCell::default();
}

/// Признак развёрнутого окна не снимаем: иначе при выходе Windows сначала сжимает
/// окно до обычного размера и только потом разворачивает, и видно мигание.
fn fullscreen(hwnd: HWND, on: bool) {
    const FRAME: isize = (WS_CAPTION.0 | WS_THICKFRAME.0) as isize;
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let (r, style) = if on {
            let mut old = RECT::default();
            let _ = GetWindowRect(hwnd, &mut old);
            SAVED.with(|s| *s.borrow_mut() = old);
            let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            (mi.rcMonitor, style & !FRAME)
        } else {
            (SAVED.with(|s| *s.borrow()), style | FRAME)
        };
        REFRAME.set(true);
        SetWindowLongPtrW(hwnd, GWL_STYLE, style);
        REFRAME.set(false);
        let _ = SetWindowPos(hwnd, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
    }
}

/// Выполняет код над состоянием; None, если вызов вложенный.
fn with<T>(hwnd: HWND, f: impl FnOnce(&mut App) -> T) -> Option<T> {
    let (r, acts) = APP.with(|a| {
        let mut a = a.try_borrow_mut().ok()?;
        let a = a.as_mut()?;
        let r = f(a);
        Some((r, std::mem::take(&mut a.acts)))
    })?;
    if !acts.is_empty() {
        perform(hwnd, acts);
    }
    Some(r)
}

fn xy(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

/// Ставит курсор сразу: пока кнопка зажата, Windows не присылает WM_SETCURSOR.
fn set_cursor(hwnd: HWND) {
    thread_local!(static HANDS: [HCURSOR; 2] = unsafe {
        let m = GetModuleHandleW(None).unwrap_or_default();
        [10usize, 11].map(|id| {
            LoadImageW(Some(m.into()), PCWSTR(id as _), IMAGE_CURSOR, 0, 0, LR_DEFAULTSIZE | LR_SHARED).map(|h| HCURSOR(h.0)).unwrap_or_default()
        })
    });
    let Some(Some(c)) = with(hwnd, |a| a.inside.then(|| a.cursor())) else { return };
    unsafe {
        SetCursor(match c {
            Cursor::Hidden => None,
            Cursor::Arrow => LoadCursorW(None, IDC_ARROW).ok(),
            Cursor::Grab => Some(HANDS.with(|h| h[0])),
            Cursor::Grabbing => Some(HANDS.with(|h| h[1])),
        });
    }
}

fn client(hwnd: HWND, l: LPARAM) -> (i32, i32) {
    let (x, y) = xy(l);
    let mut p = POINT { x, y };
    unsafe {
        let _ = ScreenToClient(hwnd, &mut p);
    }
    (p.x, p.y)
}

fn track_leave(hwnd: HWND, flags: TRACKMOUSEEVENT_FLAGS) {
    let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: flags, hwndTrack: hwnd, dwHoverTime: 0 };
    unsafe {
        let _ = TrackMouseEvent(&mut t);
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let zero = LRESULT(0);
        let def = || DefWindowProcW(hwnd, msg, wp, lp);
        let caption_button = matches!(wp.0 as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE);
        match msg {
            WM_NCCALCSIZE if wp.0 != 0 => {
                // Убираем системный заголовок, оставляя рамки для изменения размера и тень.
                if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0 {
                    return zero;
                }
                let p = lp.0 as *mut NCCALCSIZE_PARAMS;
                let top = (*p).rgrc[0].top;
                let r = def();
                (*p).rgrc[0].top = top;
                if IsZoomed(hwnd).as_bool() {
                    let dpi = GetDpiForWindow(hwnd);
                    (*p).rgrc[0].top += GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                }
                r
            }
            WM_NCHITTEST => {
                let r = def();
                if r.0 as u32 != HTCLIENT {
                    return r;
                }
                let (x, y) = client(hwnd, lp);
                LRESULT(with(hwnd, |a| a.nc_hit(x, y)).unwrap_or(HTCLIENT) as isize)
            }
            WM_NCMOUSEMOVE => {
                let (x, y) = client(hwnd, lp);
                with(hwnd, |a| a.mouse_move(x, y));
                track_leave(hwnd, TME_LEAVE | TME_NONCLIENT);
                def()
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if caption_button => zero,
            WM_NCLBUTTONUP if caption_button => {
                let act = match wp.0 as u32 {
                    HTMINBUTTON => Act::Minimize,
                    HTMAXBUTTON => Act::Maximize,
                    _ => Act::Close,
                };
                perform(hwnd, vec![act]);
                zero
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(lp);
                with(hwnd, |a| a.mouse_move(x, y));
                set_cursor(hwnd);
                track_leave(hwnd, TME_LEAVE);
                zero
            }
            WM_MOUSELEAVE | WM_NCMOUSELEAVE => {
                with(hwnd, |a| a.mouse_leave());
                zero
            }
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
                let (x, y) = xy(lp);
                SetCapture(hwnd);
                with(hwnd, |a| a.mouse_down(x, y, msg == WM_LBUTTONDBLCLK));
                set_cursor(hwnd);
                zero
            }
            WM_LBUTTONUP => {
                let (x, y) = xy(lp);
                with(hwnd, |a| a.mouse_up(x, y));
                let _ = ReleaseCapture();
                set_cursor(hwnd);
                zero
            }
            WM_RBUTTONUP => {
                let (x, y) = xy(lp);
                with(hwnd, |a| a.right_click(x, y));
                zero
            }
            WM_MBUTTONDOWN => {
                with(hwnd, |a| a.middle_click());
                zero
            }
            WM_XBUTTONDOWN => {
                with(hwnd, |a| a.side_click(if (wp.0 >> 16) & 0xffff == 1 { -1 } else { 1 }));
                LRESULT(1)
            }
            WM_CAPTURECHANGED => {
                with(hwnd, |a| a.capture_lost());
                zero
            }
            WM_MOUSEWHEEL => {
                let (x, y) = client(hwnd, lp);
                let d = (wp.0 >> 16) as i16 as f32 / 120.0;
                with(hwnd, |a| a.wheel(x, y, d));
                set_cursor(hwnd);
                zero
            }
            // Клавиша меню и Shift+F10.
            WM_CONTEXTMENU if lp.0 == -1 => {
                with(hwnd, |a| a.menu_key());
                zero
            }
            WM_KEYDOWN => {
                let down = |k: VIRTUAL_KEY| GetKeyState(k.0 as i32) < 0;
                let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
                with(hwnd, |a| a.key(VIRTUAL_KEY(wp.0 as u16), ctrl, shift, lp.0 & (1 << 30) != 0));
                zero
            }
            WM_KEYUP => {
                with(hwnd, |a| a.key_up(VIRTUAL_KEY(wp.0 as u16)));
                zero
            }
            WM_KILLFOCUS => {
                with(hwnd, |a| a.stop_hold());
                zero
            }
            WM_CHAR => {
                with(hwnd, |a| a.typed(wp.0 as u32));
                zero
            }
            WM_APPCOMMAND => {
                let cmd = ((lp.0 >> 16) as u32) & 0xfff;
                if with(hwnd, |a| a.media_key(cmd)) == Some(true) { LRESULT(1) } else { def() }
            }
            WM_SETCURSOR if lp.0 as u32 & 0xffff == HTCLIENT => {
                if with(hwnd, |a| a.cursor() != Cursor::Arrow && a.inside) == Some(true) {
                    set_cursor(hwnd);
                    LRESULT(1)
                } else {
                    def()
                }
            }
            WM_SIZE => {
                with(hwnd, |a| a.set_away(wp.0 as u32 == SIZE_MINIMIZED));
                if wp.0 as u32 != SIZE_MINIMIZED && !REFRAME.get() {
                    let (w, h) = ((lp.0 & 0xffff) as u32, ((lp.0 >> 16) & 0xffff) as u32);
                    with(hwnd, |a| a.resized(w, h, wp.0 as u32 == SIZE_MAXIMIZED));
                }
                zero
            }
            WM_DPICHANGED => {
                with(hwnd, |a| a.dpi((wp.0 & 0xffff) as f32));
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                zero
            }
            WM_GETMINMAXINFO => {
                let k = GetDpiForWindow(hwnd) as i32;
                let m = lp.0 as *mut MINMAXINFO;
                (*m).ptMinTrackSize = POINT { x: 440 * k / 96, y: 320 * k / 96 };
                zero
            }
            WM_ENTERSIZEMOVE | WM_EXITSIZEMOVE => {
                with(hwnd, |a| {
                    a.modal = msg == WM_ENTERSIZEMOVE;
                    // Окно могли перетащить на экран с HDR.
                    if !a.modal {
                        a.check_hdr();
                    }
                });
                zero
            }
            WM_TIMER | WM_MF | WM_FF | WM_WAKE => {
                let (id, ev) = ((wp.0 >> 32) as u32, wp.0 & 0xffff_ffff);
                with(hwnd, |a| {
                    match msg {
                        WM_TIMER => a.timer(wp.0),
                        WM_MF => a.mf_event(id, ev as i32),
                        WM_FF => a.ff_event(id, ev),
                        _ => a.wake(),
                    }
                    // Пока тянут окно, главный цикл стоит: рисуем отсюда.
                    if a.modal && a.dirty {
                        a.render();
                    }
                });
                zero
            }
            // Кнопки на миниатюре в панели задач.
            WM_COMMAND if (wp.0 >> 16) as u32 & 0xffff == THBN_CLICKED => {
                with(hwnd, |a| a.remote(wp.0 & 0xffff, true));
                zero
            }
            WM_PANEL => {
                with(hwnd, |a| a.remote(wp.0, false));
                zero
            }
            // Сменилось разрешение: полный экран должен остаться полным.
            WM_DISPLAYCHANGE => {
                if GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 & WS_THICKFRAME.0 == 0 {
                    let mut mi = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                    let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
                    let r = mi.rcMonitor;
                    let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                with(hwnd, |a| a.check_hdr());
                def()
            }
            WM_SOUND => {
                with(hwnd, |a| a.device_changed());
                zero
            }
            // Второй запуск передал файл сюда.
            WM_COPYDATA => {
                let d = &*(lp.0 as *const COPYDATASTRUCT);
                if d.dwData != OPEN || d.lpData.is_null() {
                    return zero;
                }
                let u = std::slice::from_raw_parts(d.lpData as *const u16, d.cbData as usize / 2);
                // Пути полные, поэтому с командами их не спутать.
                let mut wish = Wish::default();
                let v: Vec<PathBuf> = u
                    .split(|c| *c == 10)
                    .filter(|s| !s.is_empty() && !wish.add(&String::from_utf16_lossy(s)))
                    .map(|s| PathBuf::from(HSTRING::from_wide(s).to_os_string()))
                    .collect();
                let done = with(hwnd, |a| {
                    if wish != Wish::default() {
                        a.grant(wish, v.first().map(|f| f.as_path()));
                    }
                    a.receive(v)
                });
                if done.is_none() {
                    return zero;
                }
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
                LRESULT(1)
            }
            WM_DROPFILES => {
                let h = HDROP(wp.0 as _);
                let v = (0..DragQueryFileW(h, u32::MAX, None))
                    .map(|i| {
                        let mut buf = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                        let n = DragQueryFileW(h, i, Some(&mut buf)) as usize;
                        PathBuf::from(HSTRING::from_wide(&buf[..n]).to_os_string())
                    })
                    .collect();
                DragFinish(h);
                with(hwnd, |a| a.dropped(v));
                let _ = SetForegroundWindow(hwnd);
                zero
            }
            // Компьютер засыпает: останавливаемся и запоминаем место.
            WM_POWERBROADCAST if wp.0 as u32 == PBT_APMSUSPEND => {
                with(hwnd, |a| a.doze());
                LRESULT(1)
            }
            WM_DEVICECHANGE if wp.0 as u32 == DBT_DEVICEARRIVAL => {
                with(hwnd, |a| a.drive_came());
                LRESULT(1)
            }
            // Выключение компьютера: WM_CLOSE не придёт, а место в фильме надо запомнить.
            WM_ENDSESSION if wp.0 != 0 => {
                with(hwnd, |a| {
                    a.leave_hdr();
                    a.save_config();
                });
                zero
            }
            WM_CLOSE => {
                with(hwnd, |a| {
                    a.leave_hdr();
                    a.save_config();
                    a.drop_fonts();
                });
                let _ = DestroyWindow(hwnd);
                zero
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                zero
            }
            // Проводник запустился заново.
            m if m >= 0xC000 && m == *TASKBAR.get_or_init(|| RegisterWindowMessageW(w!("TaskbarButtonCreated"))) => {
                with(hwnd, |a| a.reshell());
                zero
            }
            _ => def(),
        }
    }
}
