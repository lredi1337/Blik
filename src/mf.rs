//! Основной движок: Media Foundation. Видео декодирует GPU и выводит прямо в DWM,
//! минуя наш код отрисовки.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering::Relaxed};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToGUID;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::Win32::System::Com::StructuredStorage::PropVariantToUInt32WithDefault;
use windows::core::*;

#[implement(IMFMediaEngineNotify)]
struct Notify {
    hwnd: isize,
    msg: u32,
    id: u32,
}

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, p1: usize, _p2: u32) -> Result<()> {
        // TIMEUPDATE приходит постоянно и нам не нужен: не будим поток окна.
        if event != MF_MEDIA_ENGINE_EVENT_TIMEUPDATE.0 as u32 {
            let w = WPARAM(((self.id as usize) << 32) | event as usize);
            unsafe {
                let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, w, LPARAM(p1 as isize));
            }
        }
        Ok(())
    }
}

/// Общие для всех файлов объекты; создаются при первом видео или аудио.
pub struct Ctx {
    factory: IMFMediaEngineClassFactory,
    /// Нужен только видео.
    manager: Option<IMFDXGIDeviceManager>,
}

impl Ctx {
    pub fn new() -> Result<Ctx> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let factory = CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            Ok(Ctx { factory, manager: None })
        }
    }

    fn manager(&mut self, dev: &ID3D11Device) -> Result<&IMFDXGIDeviceManager> {
        if self.manager.is_none() {
            unsafe {
                let (mut token, mut m) = (0, None);
                MFCreateDXGIDeviceManager(&mut token, &mut m)?;
                let m = m.unwrap();
                m.ResetDevice(dev, token)?;
                self.manager = Some(m);
            }
        }
        Ok(self.manager.as_ref().unwrap())
    }
}

pub struct Mf {
    e: IMFMediaEngineEx,
    boost: Arc<AtomicU32>,
    delay: Arc<AtomicI32>,
    pub id: u32,
    pub size: (u32, u32),
}

impl Mf {
    pub fn open(ctx: &mut Ctx, dev: &ID3D11Device, hwnd: HWND, msg: u32, id: u32, path: &Path, audio_only: bool, delay: f64, device: Option<&str>) -> Result<Mf> {
        unsafe {
            let mut attrs = None;
            MFCreateAttributes(&mut attrs, 3)?;
            let attrs = attrs.unwrap();
            let cb: IMFMediaEngineNotify = Notify { hwnd: hwnd.0 as isize, msg, id }.into();
            attrs.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &cb)?;
            let mut flags = 0;
            if audio_only {
                flags = MF_MEDIA_ENGINE_AUDIOONLY.0 as u32;
            } else {
                attrs.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, ctx.manager(dev)?)?;
                attrs.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            }
            let e: IMFMediaEngineEx = ctx.factory.CreateInstance(flags, &attrs)?.cast()?;
            let boost = Arc::new(AtomicU32::new(1f32.to_bits()));
            // Необязательный: если формат звука не подошёл, играем без него.
            let delay = Arc::new(AtomicI32::new((delay * 1000.0).round() as i32));
            let _ = e.InsertAudioEffect(&crate::boost::Boost::new(boost.clone(), delay.clone()), true);
            let m = Mf { e, boost, delay, id, size: (0, 0) };
            if !audio_only {
                m.e.EnableWindowlessSwapchainMode(true)?;
            }
            if let Some(d) = device {
                m.set_device(d);
            }
            // Поток байтов, а не URL: так работают пути с '#', '%' и кириллицей.
            let bs = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &HSTRING::from(path))?;
            m.e.SetSourceFromByteStream(&bs, &BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(m)
        }
    }

    pub fn on_metadata(&mut self) {
        let (mut w, mut h) = (0, 0);
        unsafe {
            // Размер с учётом пропорций пикселя.
            if self.e.GetNativeVideoSize(Some(&mut w), Some(&mut h)).is_ok() {
                let (mut ax, mut ay) = (0, 0);
                if self.e.GetVideoAspectRatio(Some(&mut ax), Some(&mut ay)).is_ok() && ax > 0 && ay > 0 {
                    w = (h as u64 * ax as u64 / ay as u64) as u32;
                }
                self.size = (w, h);
            }
        }
    }

    pub fn has_video(&self) -> bool {
        unsafe { self.e.HasVideo().as_bool() }
    }
    pub fn has_audio(&self) -> bool {
        unsafe { self.e.HasAudio().as_bool() }
    }
    /// Звуковые дорожки: номер потока и включён ли он.
    fn audio_streams(&self) -> Vec<(u32, bool)> {
        unsafe {
            let n = self.e.GetNumberOfStreams().unwrap_or(0);
            (0..n)
                .filter(|i| {
                    self.e.GetStreamAttribute(*i, &MF_MT_MAJOR_TYPE).ok().and_then(|v| PropVariantToGUID(&v).ok()) == Some(MFMediaType_Audio)
                })
                .map(|i| (i, self.e.GetStreamSelection(i).is_ok_and(|b| b.as_bool())))
                .collect()
        }
    }
    pub fn audio_now(&self) -> Option<usize> {
        self.audio_streams().iter().position(|s| s.1)
    }
    /// Включает дорожку n из total; false: Windows видит файл иначе, нужен ffmpeg.
    pub fn select_audio(&self, n: usize, total: usize) -> bool {
        let v = self.audio_streams();
        if v.len() != total {
            return false;
        }
        unsafe {
            let ok = v.iter().enumerate().all(|(k, s)| self.e.SetStreamSelection(s.0, k == n).is_ok());
            ok && self.e.ApplyStreamSelections().is_ok()
        }
    }
    /// Играть через это устройство. Без вызова играет через системное, но вернуться к нему нельзя.
    pub fn set_device(&self, id: &str) {
        unsafe {
            let _ = self.e.cast::<IMFMediaEngineAudioEndpointId>().and_then(|e| e.SetAudioEndpointId(&HSTRING::from(id)));
        }
    }
    pub fn swapchain(&self) -> Option<HANDLE> {
        unsafe { self.e.GetVideoSwapchainHandle().ok().filter(|h| !h.is_invalid()) }
    }
    pub fn set_size(&self, w: i32, h: i32) {
        let r = RECT { left: 0, top: 0, right: w, bottom: h };
        unsafe {
            let _ = self.e.UpdateVideoStream(None, Some(&r), None);
        }
    }
    pub fn play(&self) {
        unsafe {
            let _ = self.e.Play();
        }
    }
    pub fn pause(&self) {
        unsafe {
            let _ = self.e.Pause();
        }
    }
    /// Следующий кадр на паузе.
    pub fn step(&self) -> bool {
        unsafe { self.e.FrameStep(true).is_ok() }
    }
    pub fn pos(&self) -> f64 {
        unsafe { self.e.GetCurrentTime() }
    }
    pub fn duration(&self) -> f64 {
        let d = unsafe { self.e.GetDuration() };
        if d.is_finite() { d } else { 0.0 }
    }
    /// Показано и пропущено кадров.
    pub fn frames(&self) -> Option<(u32, u32)> {
        let get = |id| unsafe {
            let v = self.e.GetStatistics(id).ok()?;
            Some(PropVariantToUInt32WithDefault(&v, 0))
        };
        Some((get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_RENDERED)?, get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_DROPPED)?))
    }
    pub fn seeking(&self) -> bool {
        unsafe { self.e.IsSeeking().as_bool() }
    }
    pub fn seek(&self, t: f64, fast: bool) {
        let mode = if fast { MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE } else { MF_MEDIA_ENGINE_SEEK_MODE_NORMAL };
        unsafe {
            let _ = self.e.SetCurrentTimeEx(t, mode);
        }
    }
    /// Сдвиг звука в секундах; слышен, когда доиграет уже готовый звук (меньше секунды).
    pub fn set_delay(&self, d: f64) {
        self.delay.store((d * 1000.0).round() as i32, Relaxed);
    }
    pub fn set_volume(&self, v: f32) {
        self.boost.store(v.max(1.0).to_bits(), Relaxed);
        unsafe {
            let _ = self.e.SetVolume(v.min(1.0) as f64);
        }
    }
    pub fn set_rate(&self, r: f64) {
        unsafe {
            let _ = self.e.SetDefaultPlaybackRate(r);
            let _ = self.e.SetPlaybackRate(r);
        }
    }
}

impl Drop for Mf {
    fn drop(&mut self) {
        unsafe {
            let _ = self.e.Shutdown();
        }
    }
}
