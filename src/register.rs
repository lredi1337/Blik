//! `blik --register` добавляет Blik в «Приложения по умолчанию» текущего пользователя.
//! Сами привязки Windows разрешает менять только человеку, в Параметрах.

use crate::lang::{tr, trf};
use crate::files::{AUDIO, IMAGE, VIDEO};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;

fn set(key: &str, name: &str, val: &str) -> Result<()> {
    let v = HSTRING::from(val);
    unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr() as _), (v.len() as u32 + 1) * 2).ok()
    }
}

/// Тип, название, номер значка в ресурсах, расширения.
const TYPES: [(&str, &str, u32, &[&str]); 3] = [("Blik.Image", "t_image", 3, IMAGE), ("Blik.Video", "t_video", 2, VIDEO), ("Blik.Audio", "t_audio", 4, AUDIO)];

fn icon(id: &str, n: u32) -> Result<()> {
    let exe = std::env::current_exe().map_err(|_| Error::from_thread())?;
    let (k, v) = (format!("Software\\Classes\\{id}"), format!("\"{}\",-{n}", exe.display()));
    set(&format!("{k}\\DefaultIcon"), "", &v)?;
    // Значок в углу миниатюры: на фото и обложках не нужен, на видео отличает его от фото.
    set(&k, "TypeOverlay", &if n == 2 { v.replace('"', "") } else { String::new() })
}

/// Плеер уже зарегистрирован старой версией: меняем значки файлов без участия человека.
pub fn refresh_icons() {
    let get = |k: &str| {
        let mut b = [0u16; 600];
        let mut n = size_of_val(&b) as u32;
        let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(k), None, RRF_RT_REG_SZ, None, Some(b.as_mut_ptr() as _), Some(&mut n)) };
        r.is_ok().then(|| String::from_utf16_lossy(&b[..(n as usize / 2).saturating_sub(1)]))
    };
    let Ok(exe) = std::env::current_exe() else { return };
    // Другая копия программы чужую регистрацию не трогает.
    let old = format!("\"{}\",0", exe.display());
    let mut changed = false;
    for (id, _, n, _) in TYPES {
        if get(&format!("Software\\Classes\\{id}\\DefaultIcon")).is_some_and(|v| v.eq_ignore_ascii_case(&old)) {
            changed |= icon(id, n).is_ok();
        }
    }
    if changed {
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
    }
}

fn register() -> Result<()> {
    let exe = std::env::current_exe().map_err(|_| Error::from_thread())?;
    let exe = exe.display();
    for (id, name, n, exts) in TYPES {
        let k = format!("Software\\Classes\\{id}");
        set(&k, "", tr(name))?;
        icon(id, n)?;
        set(&format!("{k}\\shell\\open\\command"), "", &format!("\"{exe}\" \"%1\""))?;
        for e in exts {
            set("Software\\Blik\\Capabilities\\FileAssociations", &format!(".{e}"), id)?;
        }
    }
    set("Software\\Blik\\Capabilities", "ApplicationName", "Blik")?;
    set("Software\\Blik\\Capabilities", "ApplicationDescription", tr("about_app"))?;
    set("Software\\RegisteredApplications", "Blik", "Software\\Blik\\Capabilities")
}

fn unregister() {
    unsafe {
        for k in ["Software\\Classes\\Blik.Image", "Software\\Classes\\Blik.Video", "Software\\Classes\\Blik.Audio", "Software\\Blik"] {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(k));
        }
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, w!("Software\\RegisteredApplications"), w!("Blik"));
    }
}

pub fn run(on: bool) {
    let mut err = None;
    if on {
        err = register().err();
    } else {
        unregister();
    }
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        if let Some(e) = err {
            MessageBoxW(None, &HSTRING::from(trf("e_reg", &[&e])), w!("Blik"), MB_ICONERROR);
        } else if on {
            ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=Blik"), None, None, SW_SHOWNORMAL);
        }
    }
}
