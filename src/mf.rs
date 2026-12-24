//! Основной движок: Media Foundation. Видео декодирует GPU и выводит прямо в DWM,
//! минуя наш код отрисовки.

use crate::look::Show;
use crate::own::Own;
use std::cell::RefCell;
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
    /// Готовый движок Windows: нужен редко, когда не справился свой.
    factory: Option<IMFMediaEngineClassFactory>,
    /// Нужен только видео.
    manager: Option<IMFDXGIDeviceManager>,
}

impl Ctx {
    pub fn new() -> Result<Ctx> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            Ok(Ctx { factory: None, manager: None })
        }
    }

    fn factory(&mut self) -> Result<&IMFMediaEngineClassFactory> {
        if self.factory.is_none() {
            self.factory = Some(unsafe { CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)? });
        }
        Ok(self.factory.as_ref().unwrap())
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

/// Готовый движок Windows.
struct Win {
    e: IMFMediaEngineEx,
    boost: Arc<AtomicU32>,
    delay: Arc<AtomicI32>,
    size: (u32, u32),
}

enum Core {
    Win(Win),
    /// Команды приходят только из потока окна.
    Own(RefCell<Own>),
}

/// Видео и музыка через системные декодеры: видео своим движком, остальное готовым.
pub struct Mf {
    core: Core,
    pub id: u32,
    pub size: (u32, u32),
}

/// Одна и та же команда любому из двух движков.
macro_rules! both {
    ($s:expr, $m:ident => $a:expr, $o:ident => $b:expr) => {
        match &$s.core {
            Core::Win($m) => $a,
            #[allow(unused_mut)]
            Core::Own(c) => {
                let mut $o = c.borrow_mut();
                $b
            }
        }
    };
}

impl Mf {
    /// own: своим движком.
    pub fn open(ctx: &mut Ctx, dev: &ID3D11Device, hwnd: HWND, msg: u32, id: u32, path: &Path, own: bool, audio_only: bool, delay: f64, device: Option<&str>, eco: bool, look: Show) -> Result<Mf> {
        let core = if own {
            let screen = if audio_only { None } else { Some((ctx.manager(dev)?, dev)) };
            Core::Own(RefCell::new(Own::open(screen, hwnd, msg, id, path, delay, look)?))
        } else {
            Core::Win(Win::open(ctx, dev, hwnd, msg, id, path, audio_only, delay, device, eco)?)
        };
        Ok(Mf { core, id, size: (0, 0) })
    }
    pub fn is_own(&self) -> bool {
        matches!(self.core, Core::Own(_))
    }
    pub fn on_metadata(&mut self) {
        self.size = match &mut self.core {
            Core::Win(m) => {
                m.on_metadata();
                m.size
            }
            Core::Own(c) => {
                let o = c.get_mut();
                o.on_metadata();
                o.size
            }
        }
    }
    pub fn has_video(&self) -> bool {
        both!(self, m => m.has_video(), o => o.has_video())
    }
    /// Видео в HDR, и показать его таким можно.
    pub fn is_hdr(&self) -> bool {
        both!(self, _m => false, o => o.is_hdr())
    }
    pub fn has_audio(&self) -> bool {
        both!(self, m => m.has_audio(), o => o.has_audio())
    }
    /// В файле есть звук, но Windows его не понимает.
    pub fn is_dumb(&self) -> bool {
        !self.has_audio() && both!(self, m => !m.audio_streams().is_empty(), o => o.has_unknown_sound())
    }
    pub fn audio_now(&self) -> Option<usize> {
        both!(self, m => m.audio_now(), o => o.audio_now())
    }
    /// Включает дорожку n из total; false: Windows видит файл иначе, нужен ffmpeg.
    pub fn select_audio(&self, n: usize, total: usize) -> bool {
        both!(self, m => m.select_audio(n, total), o => o.select_audio(n, total))
    }
    /// Свой движок следит за устройством сам.
    pub fn set_device(&self, id: &str) {
        both!(self, m => m.set_device(id), _o => ())
    }
    /// Звуковое устройство пропало или сменилось.
    pub fn resume_sound(&self) {
        both!(self, _m => (), o => o.resume_sound())
    }
    /// Видно ли окно.
    pub fn show(&self, on: bool) {
        both!(self, _m => (), o => o.show(on))
    }
    pub fn swapchain(&self) -> Option<HANDLE> {
        both!(self, m => m.swapchain(), o => o.swapchain())
    }
    pub fn set_eco(&self, on: bool) {
        both!(self, m => m.set_eco(on), _o => ())
    }
    /// Яркость, цвет и резкость; готовый движок их менять не умеет.
    pub fn set_look(&self, l: Show) {
        both!(self, _m => (), o => o.set_look(l))
    }
    pub fn set_size(&self, w: i32, h: i32) {
        both!(self, m => m.set_size(w, h), o => o.set_size(w, h))
    }
    pub fn play(&self) {
        both!(self, m => m.play(), o => o.play())
    }
    pub fn pause(&self) {
        both!(self, m => m.pause(), o => o.pause())
    }
    /// Следующий кадр на паузе.
    pub fn back(&mut self) -> bool {
        both!(self, _m => false, o => o.back())
    }
    pub fn step(&self) -> bool {
        both!(self, m => m.step(), o => o.step())
    }
    pub fn pos(&self) -> f64 {
        both!(self, m => m.pos(), o => o.pos())
    }
    pub fn duration(&self) -> f64 {
        both!(self, m => m.duration(), o => o.duration())
    }
    /// Показано и пропущено кадров.
    pub fn frames(&self) -> Option<(u32, u32)> {
        both!(self, m => m.frames(), o => Some(o.frames()))
    }
    pub fn seeking(&self) -> bool {
        both!(self, m => m.seeking(), o => o.seeking())
    }
    /// Готовит этот трек вслед за prev; false: без паузы не выйдет.
    pub fn follow(&mut self, prev: &Mf) -> bool {
        match (&mut self.core, &prev.core) {
            (Core::Own(a), Core::Own(b)) => a.get_mut().follow(&b.borrow()),
            _ => return false,
        }
        true
    }
    /// Звук уже перешёл на этот трек сам.
    pub fn going(&self) -> bool {
        both!(self, _m => false, o => o.going())
    }
    /// Доиграно до конца и с тех пор не перемотано.
    pub fn over(&self) -> bool {
        both!(self, m => unsafe { m.e.IsEnded().as_bool() }, o => o.over())
    }
    pub fn seek(&self, t: f64, fast: bool) {
        both!(self, m => m.seek(t, fast), o => o.seek(t, fast))
    }
    pub fn set_delay(&self, d: f64) {
        both!(self, m => m.set_delay(d), o => o.set_delay(d))
    }
    pub fn set_volume(&self, v: f32) {
        both!(self, m => m.set_volume(v), o => o.set_volume(v))
    }
    pub fn set_rate(&self, r: f64) {
        both!(self, m => m.set_rate(r), o => o.set_rate(r))
    }
}

impl Win {
    fn open(ctx: &mut Ctx, dev: &ID3D11Device, hwnd: HWND, msg: u32, id: u32, path: &Path, audio_only: bool, delay: f64, device: Option<&str>, eco: bool) -> Result<Win> {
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
            let e: IMFMediaEngineEx = ctx.factory()?.CreateInstance(flags, &attrs)?.cast()?;
            let boost = Arc::new(AtomicU32::new(1f32.to_bits()));
            // Необязательный: если формат звука не подошёл, играем без него.
            let delay = Arc::new(AtomicI32::new((delay * 1000.0).round() as i32));
            let _ = e.InsertAudioEffect(&crate::boost::Boost::new(boost.clone(), delay.clone()), true);
            let m = Win { e, boost, delay, size: (0, 0) };
            if !audio_only {
                m.e.EnableWindowlessSwapchainMode(true)?;
            }
            if let Some(d) = device {
                m.set_device(d);
            }
            if eco {
                m.set_eco(true);
            }
            // Поток байтов, а не URL: так работают пути с '#', '%' и кириллицей.
            let bs = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &HSTRING::from(path))?;
            m.e.SetSourceFromByteStream(&bs, &BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(m)
        }
    }

    fn on_metadata(&mut self) {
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

    fn has_video(&self) -> bool {
        unsafe { self.e.HasVideo().as_bool() }
    }
    fn has_audio(&self) -> bool {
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
    fn audio_now(&self) -> Option<usize> {
        self.audio_streams().iter().position(|s| s.1)
    }
    /// Включает дорожку n из total; false: Windows видит файл иначе, нужен ffmpeg.
    fn select_audio(&self, n: usize, total: usize) -> bool {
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
    fn set_device(&self, id: &str) {
        unsafe {
            let _ = self.e.cast::<IMFMediaEngineAudioEndpointId>().and_then(|e| e.SetAudioEndpointId(&HSTRING::from(id)));
        }
    }
    /// Короткая очередь кадров: Full HD занимает на 20 МБ меньше.
    fn set_eco(&self, on: bool) {
        unsafe {
            let _ = self.e.SetRealTimeMode(on);
        }
    }
    fn swapchain(&self) -> Option<HANDLE> {
        unsafe { self.e.GetVideoSwapchainHandle().ok().filter(|h| !h.is_invalid()) }
    }
    fn set_size(&self, w: i32, h: i32) {
        let r = RECT { left: 0, top: 0, right: w, bottom: h };
        unsafe {
            let _ = self.e.UpdateVideoStream(None, Some(&r), None);
        }
    }
    fn play(&self) {
        unsafe {
            let _ = self.e.Play();
        }
    }
    fn pause(&self) {
        unsafe {
            let _ = self.e.Pause();
        }
    }
    /// Следующий кадр на паузе.
    fn step(&self) -> bool {
        unsafe { self.e.FrameStep(true).is_ok() }
    }
    fn pos(&self) -> f64 {
        unsafe { self.e.GetCurrentTime() }
    }
    fn duration(&self) -> f64 {
        let d = unsafe { self.e.GetDuration() };
        if d.is_finite() { d } else { 0.0 }
    }
    /// Показано и пропущено кадров.
    fn frames(&self) -> Option<(u32, u32)> {
        let get = |id| unsafe {
            let v = self.e.GetStatistics(id).ok()?;
            Some(PropVariantToUInt32WithDefault(&v, 0))
        };
        Some((get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_RENDERED)?, get(MF_MEDIA_ENGINE_STATISTIC_FRAMES_DROPPED)?))
    }
    fn seeking(&self) -> bool {
        unsafe { self.e.IsSeeking().as_bool() }
    }
    fn seek(&self, t: f64, fast: bool) {
        let mode = if fast { MF_MEDIA_ENGINE_SEEK_MODE_APPROXIMATE } else { MF_MEDIA_ENGINE_SEEK_MODE_NORMAL };
        unsafe {
            let _ = self.e.SetCurrentTimeEx(t, mode);
        }
    }
    /// Сдвиг звука в секундах; слышен, когда доиграет уже готовый звук (меньше секунды).
    fn set_delay(&self, d: f64) {
        self.delay.store((d * 1000.0).round() as i32, Relaxed);
    }
    fn set_volume(&self, v: f32) {
        self.boost.store(v.max(1.0).to_bits(), Relaxed);
        unsafe {
            let _ = self.e.SetVolume(v.min(1.0) as f64);
        }
    }
    fn set_rate(&self, r: f64) {
        unsafe {
            let _ = self.e.SetDefaultPlaybackRate(r);
            let _ = self.e.SetPlaybackRate(r);
        }
    }
}

impl Drop for Win {
    fn drop(&mut self) {
        unsafe {
            let _ = self.e.Shutdown();
        }
    }
}
