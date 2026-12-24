//! Экран с HDR: включён ли на нём этот режим, и как его включить на время фильма.

use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;

/// Какой это экран для Windows.
#[derive(Clone, Copy)]
pub struct Screen {
    adapter: LUID,
    id: u32,
    /// Умеет HDR, и показывает ли его сейчас.
    pub able: bool,
    pub on: bool,
}

fn head(kind: DISPLAYCONFIG_DEVICE_INFO_TYPE, size: usize, adapter: LUID, id: u32) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: kind, size: size as u32, adapterId: adapter, id }
}

/// Экран, на котором сейчас окно.
pub fn of(hwnd: HWND) -> Option<Screen> {
    unsafe {
        let mut m = MONITORINFOEXW::default();
        m.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut m as *mut _ as _).as_bool() {
            return None;
        }
        let (mut np, mut nm) = (0, 0);
        GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm).ok().ok()?;
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None).ok().ok()?;
        paths.iter().take(np as usize).find_map(|p| {
            let s = &p.sourceInfo;
            let mut n = DISPLAYCONFIG_SOURCE_DEVICE_NAME { header: head(DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(), s.adapterId, s.id), ..Default::default() };
            if DisplayConfigGetDeviceInfo(&mut n.header) != 0 || n.viewGdiDeviceName != m.szDevice {
                return None;
            }
            let t = &p.targetInfo;
            let mut c = DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO { header: head(DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO, size_of::<DISPLAYCONFIG_GET_ADVANCED_COLOR_INFO>(), t.adapterId, t.id), ..Default::default() };
            if DisplayConfigGetDeviceInfo(&mut c.header) != 0 {
                return None;
            }
            // Биты: умеет, включено, широкий цвет без HDR, запрещено.
            let v = c.Anonymous.value;
            Some(Screen { adapter: t.adapterId, id: t.id, able: v & 1 != 0 && v & 8 == 0, on: v & 2 != 0 && v & 4 == 0 })
        })
    }
}

impl Screen {
    /// Просит Windows включить или выключить HDR.
    pub fn turn(&self, on: bool) -> bool {
        let mut c = DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE { header: head(DISPLAYCONFIG_DEVICE_INFO_SET_ADVANCED_COLOR_STATE, size_of::<DISPLAYCONFIG_SET_ADVANCED_COLOR_STATE>(), self.adapter, self.id), ..Default::default() };
        c.Anonymous.value = on as u32;
        unsafe { DisplayConfigSetDeviceInfo(&c.header) == 0 }
    }
}
