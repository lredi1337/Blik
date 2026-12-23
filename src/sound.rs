//! Звуковые устройства: какие есть, какое выбрал человек и куда играть сейчас.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;

/// Имя для Windows и имя для человека.
pub type Device = (String, String);

/// Выбор человека; None: туда же, куда вся Windows.
static CHOSEN: Mutex<Option<Device>> = Mutex::new(None);
/// Растёт при каждой смене выбора, чтобы звуковой поток заметил её сразу.
static TURN: AtomicU32 = AtomicU32::new(0);

/// Выбранное устройство, которое не приняло звук, и знает ли об этом человек.
static REFUSED: Mutex<Option<(String, bool)>> = Mutex::new(None);

/// Устройство не приняло звук; true, если оно выбрано вручную и есть куда отступить.
pub fn refuse(id: &str) -> bool {
    if chosen().is_none_or(|c| c.0 != id) || default_id().is_none_or(|d| d == id) {
        return false;
    }
    *REFUSED.lock().unwrap() = Some((id.into(), false));
    true
}

/// Отказ, о котором ещё не говорили.
pub fn news() -> bool {
    REFUSED.lock().unwrap().as_mut().is_some_and(|r| !std::mem::replace(&mut r.1, true))
}

pub fn choose(d: Option<Device>) {
    *REFUSED.lock().unwrap() = None;
    *CHOSEN.lock().unwrap() = d;
    TURN.fetch_add(1, Relaxed);
}
pub fn chosen() -> Option<Device> {
    CHOSEN.lock().unwrap().clone()
}
pub fn turn() -> u32 {
    TURN.load(Relaxed)
}

fn all() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn id(d: &IMMDevice) -> Result<String> {
    unsafe {
        let p = d.GetId()?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        Ok(s)
    }
}

/// Выбранное устройство, если оно подключено.
fn mine(en: &IMMDeviceEnumerator) -> Option<IMMDevice> {
    let (id, _) = chosen()?;
    if REFUSED.lock().unwrap().as_ref().is_some_and(|r| r.0 == id) {
        return None;
    }
    unsafe {
        let d = en.GetDevice(&HSTRING::from(id)).ok()?;
        (d.GetState().ok()? == DEVICE_STATE_ACTIVE).then_some(d)
    }
}

/// Куда играть сейчас. Выбранное отключено: пока играем туда же, куда Windows.
pub fn target() -> Result<(IMMDevice, String)> {
    let en = all()?;
    let d = match mine(&en) {
        Some(d) => d,
        None => unsafe { en.GetDefaultAudioEndpoint(eRender, eConsole)? },
    };
    let s = id(&d)?;
    Ok((d, s))
}

/// Системное устройство.
pub fn default_id() -> Option<String> {
    id(&unsafe { all().ok()?.GetDefaultAudioEndpoint(eRender, eConsole) }.ok()?).ok()
}

pub fn target_id() -> Option<String> {
    target().ok().map(|t| t.1)
}

/// Имя выбранного устройства, если оно подключено.
pub fn mine_id() -> Option<String> {
    chosen()?;
    id(&mine(&all().ok()?)?).ok()
}

/// Подключённые устройства.
pub fn list() -> Vec<Device> {
    let get = || -> Result<Vec<Device>> {
        unsafe {
            let c = all()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let one = |n: u32| -> Result<Device> {
                let d = c.Item(n)?;
                let v = d.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_Device_FriendlyName)?;
                let p = PropVariantToStringAlloc(&v)?;
                let name = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as _));
                Ok((id(&d)?, name))
            };
            Ok((0..c.GetCount()?).filter_map(|n| one(n).ok()).collect())
        }
    };
    get().unwrap_or_default()
}

#[implement(IMMNotificationClient)]
struct Notify {
    hwnd: isize,
    msg: u32,
}

impl Notify {
    fn tell(&self) -> Result<()> {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }
}

impl IMMNotificationClient_Impl for Notify_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> {
        self.tell()
    }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> {
        Ok(())
    }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> {
        self.tell()
    }
    fn OnDefaultDeviceChanged(&self, _: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        self.tell()
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

/// Сообщает окну, что устройство подключили или отключили. Нужен, только когда выбрано своё.
pub struct Watch {
    en: IMMDeviceEnumerator,
    cb: IMMNotificationClient,
}

impl Watch {
    pub fn new(hwnd: HWND, msg: u32) -> Option<Watch> {
        let (en, cb) = (all().ok()?, Notify { hwnd: hwnd.0 as isize, msg }.into());
        unsafe { en.RegisterEndpointNotificationCallback(&cb).ok()? };
        Some(Watch { en, cb })
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            let _ = self.en.UnregisterEndpointNotificationCallback(&self.cb);
        }
    }
}
