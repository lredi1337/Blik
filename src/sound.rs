//! Звуковые устройства: какие есть, какое выбрал человек и куда играть сейчас.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::time::{Duration, Instant};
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

/// Выбранное устройство, которое не приняло звук, знает ли об этом человек и когда проверяли в последний раз.
static REFUSED: Mutex<Option<(String, bool, Instant)>> = Mutex::new(None);
/// Как часто проверять, не освободилось ли занятое устройство.
const RETRY: Duration = Duration::from_secs(4);

/// Устройство не приняло звук; true, если оно выбрано вручную и есть куда отступить.
pub fn refuse(id: &str) -> bool {
    if chosen().is_none_or(|c| c.0 != id) || default_id().is_none_or(|d| d == id) {
        return false;
    }
    *REFUSED.lock().unwrap() = Some((id.into(), false, Instant::now()));
    true
}

/// Примет ли устройство обычный звук: его могла занять целиком другая программа.
pub fn free(id: &str) -> bool {
    let wave = WAVEFORMATEX { wFormatTag: 3, nChannels: 2, nSamplesPerSec: 48000, nAvgBytesPerSec: 384_000, nBlockAlign: 8, wBitsPerSample: 32, cbSize: 0 };
    let test = || -> Result<()> {
        unsafe {
            let cl: IAudioClient = all()?.GetDevice(&HSTRING::from(id))?.Activate(CLSCTX_ALL, None)?;
            cl.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, 0, 0, &wave, None)
        }
    };
    test().is_ok()
}

/// Выбранное устройство снова свободно: возвращаемся на него.
pub fn forgive() {
    let id = match REFUSED.lock().unwrap().as_mut() {
        Some(r) if r.2.elapsed() > RETRY => {
            r.2 = Instant::now();
            r.0.clone()
        }
        _ => return,
    };
    if free(&id) {
        *REFUSED.lock().unwrap() = None;
    }
}

/// Отказ, о котором ещё не говорили.
pub fn news() -> bool {
    REFUSED.lock().unwrap().as_mut().is_some_and(|r| !std::mem::replace(&mut r.1, true))
}

/// Занимать устройство монопольно, и говорили ли уже, что не вышло.
static ALONE: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn set_alone(on: bool) {
    BUSY.store(false, Relaxed);
    if ALONE.swap(on, Relaxed) != on {
        TURN.fetch_add(1, Relaxed);
    }
}
pub fn alone() -> bool {
    ALONE.load(Relaxed)
}
/// Занять не вышло; true, если об этом ещё не говорили.
pub fn busy() -> bool {
    !BUSY.swap(true, Relaxed)
}

/// В каком виде устройство берёт числа: сколько бит занимает и сколько из них настоящих.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Form {
    room: u16,
    bits: u16,
}

impl Form {
    pub fn size(self) -> usize {
        self.room as usize / 8
    }
    fn wave(self, hz: u32) -> WAVEFORMATEXTENSIBLE {
        let block = self.room / 8 * 2;
        WAVEFORMATEXTENSIBLE {
            Format: WAVEFORMATEX { wFormatTag: 0xfffe, nChannels: 2, nSamplesPerSec: hz, nAvgBytesPerSec: hz * block as u32, nBlockAlign: block, wBitsPerSample: self.room, cbSize: 22 },
            Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: self.bits },
            dwChannelMask: 3,
            // Целые числа.
            SubFormat: GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71),
        }
    }
    /// Переводит дробные отсчёты в целые. Записанное в файле попадает на выход бит в бит.
    pub fn put(self, from: &[f32], to: &mut [u8]) {
        let (n, top) = (self.size(), 2f64.powi(self.bits as i32 - 1));
        for (x, b) in from.iter().zip(to.chunks_exact_mut(n)) {
            let v = (*x as f64 * top).round().clamp(-top, top - 1.0) as i32;
            // Настоящие биты прижаты к старшему краю.
            b.copy_from_slice(&(v << (32 - self.bits)).to_le_bytes()[4 - n..]);
        }
    }
}

const FORMS: [Form; 4] = [Form { room: 32, bits: 32 }, Form { room: 32, bits: 24 }, Form { room: 24, bits: 24 }, Form { room: 16, bits: 16 }];

fn form(cl: &IAudioClient, hz: u32) -> Option<Form> {
    FORMS.into_iter().find(|f| unsafe { cl.IsFormatSupported(AUDCLNT_SHAREMODE_EXCLUSIVE, &f.wave(hz).Format, None) } == S_OK)
}

/// Берёт ли нынешнее устройство такую частоту напрямую.
pub fn direct(hz: u32) -> bool {
    alone() && target().and_then(|(d, _)| unsafe { d.Activate::<IAudioClient>(CLSCTX_ALL, None) }).is_ok_and(|cl| form(&cl, hz).is_some())
}

/// Занимает устройство целиком: звук идёт мимо общего микшера Windows.
pub fn grab(d: &IMMDevice, hz: u32) -> Option<(IAudioClient, Form)> {
    unsafe {
        let mut cl: IAudioClient = d.Activate(CLSCTX_ALL, None).ok()?;
        let f = form(&cl, hz)?;
        let w = f.wave(hz);
        let (mut step, mut room) = (0, 1_000_000);
        let _ = cl.GetDevicePeriod(Some(&mut step), None);
        for _ in 0..2 {
            match cl.Initialize(AUDCLNT_SHAREMODE_EXCLUSIVE, 0, room, step, &w.Format, None) {
                Ok(()) => return Some((cl, f)),
                // Размер запаса должен быть кратен шагу устройства: берём подсказанный.
                Err(e) if e.code() == AUDCLNT_E_BUFFER_SIZE_NOT_ALIGNED => {
                    let n = cl.GetBufferSize().ok()?;
                    room = (n as f64 * 1e7 / hz as f64).round() as i64;
                    cl = d.Activate(CLSCTX_ALL, None).ok()?;
                }
                Err(_) => return None,
            }
        }
        None
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn puts_exact_bits() {
        let v: Vec<f32> = [-32768, -12345, -1, 0, 1, 32767].iter().map(|x| *x as f32 / 32768.0).collect();
        let put = |f: Form| {
            let mut b = vec![0u8; v.len() * f.size()];
            f.put(&v, &mut b);
            b
        };
        let short: Vec<u8> = [-32768i16, -12345, -1, 0, 1, 32767].iter().flat_map(|x| x.to_le_bytes()).collect();
        assert_eq!(put(FORMS[3]), short);
        // Во всех остальных видах старшие 16 бит те же, а младшие пустые.
        for f in &FORMS[..3] {
            let b = put(*f);
            let high: Vec<u8> = b.chunks_exact(f.size()).flat_map(|c| [c[f.size() - 2], c[f.size() - 1]]).collect();
            assert!(high == short && b.chunks_exact(f.size()).all(|c| c[0] == 0), "{f:?}");
        }
        let mut b = [0u8; 4];
        FORMS[0].put(&[3.0], &mut b);
        assert_eq!(b, i32::MAX.to_le_bytes());
    }
}
