//! Свой движок видео. Декодеры те же, системные, но очередь кадров держим сами:
//! она короткая и не разрастается после перемоток, как у IMFMediaEngine.
//! Картинку и звук читают из файла два независимых потока, их связывают общие часы.

use crate::ff::{self, Shared};
use crate::hard::{Form, Hard, Pic};
use crate::look::{Show, Shader, Tone, texture};
use crate::pcm::Pcm;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::DCompositionCreateSurfaceHandle;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows::core::*;

pub const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const FILE: u32 = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
/// Перемотка точнее этого не бывает: время кадров в файлах округлено.
const EPS: f64 = 0.002;
/// Кадр виден не сразу после вывода: отдаём его на столько секунд раньше.
const EARLY: f64 = 0.02;

/// Что прочитал о файле поток картинки.
#[derive(Clone, Default)]
struct Facts {
    size: (u32, u32),
    duration: f64,
    /// Номера звуковых потоков в файле, которые Windows умеет играть, и общее их число.
    sounds: Vec<u32>,
    total: usize,
    hdr: bool,
    /// Звук, который файл предлагает сам.
    first: usize,
    /// Сколько секунд пустоты кодер добавил в начале и в конце.
    edges: (f64, f64),
}

/// Поручения потоку картинки.
#[derive(Default)]
struct Orders {
    quit: bool,
    /// Окно прочло сведения о файле, можно показывать.
    go: bool,
    /// Место, быстро ли (ближайший ключевой кадр), и новые часы.
    seek: Option<(f64, bool, Option<Arc<Shared>>)>,
    /// Те же кадры, но другие часы: сменились скорость или дорожка.
    clock: Option<Arc<Shared>>,
    step: bool,
    /// Вместо места в seek показать кадр, который идёт прямо перед этим временем.
    before: Option<f64>,
    size: (u32, u32),
    look: Show,
    asleep: bool,
}

struct Ctl {
    hwnd: isize,
    msg: u32,
    id: u32,
    o: Mutex<Orders>,
    bell: Condvar,
    facts: Mutex<Facts>,
    seeking: AtomicBool,
    shown: AtomicU32,
    lost: AtomicU32,
}

impl Ctl {
    fn post(&self, ev: i32) {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), self.msg, WPARAM(((self.id as usize) << 32) | ev as usize), LPARAM(0));
        }
    }
    fn tell(&self, f: impl FnOnce(&mut Orders)) {
        f(&mut self.o.lock().unwrap());
        self.bell.notify_all();
    }
}

/// COM для потока: без закрытия каждый поток оставлял бы после себя системные ресурсы.
pub struct Com;

impl Com {
    pub fn new() -> Com {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        Com
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

/// Поверхность, общая с окном; у каждого потока своя ссылка на неё.
struct Surface(HANDLE);
unsafe impl Send for Surface {}

impl Surface {
    fn again(&self) -> Result<HANDLE> {
        let mut h = HANDLE::default();
        unsafe {
            let p = GetCurrentProcess();
            DuplicateHandle(p, self.0, p, &mut h, 0, false, DUPLICATE_SAME_ACCESS)?;
        }
        Ok(h)
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Чтение звука: одно на весь файл. Windows теряет по два объекта на каждое открытие MKV,
/// поэтому перемотка файл заново не открывает.
/// Второе поле: из файла уже читали.
type Voice = Arc<Mutex<Option<(Pass<IMFSourceReader>, bool)>>>;

/// Объекты Direct3D и Media Foundation можно передавать между потоками, если устройство защищено.
struct Pass<T>(T);
unsafe impl<T> Send for Pass<T> {}

impl<T: std::io::Read> std::io::Read for Pass<T> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(b)
    }
}

/// С какой частотой играть музыку: со своей, если устройство берёт её напрямую.
fn frequency(r: &IMFSourceReader, n: u32) -> u32 {
    crate::pcm::native(r, n).filter(|hz| crate::sound::direct(*hz)).unwrap_or(crate::pcm::RATE)
}

pub struct Own {
    pub id: u32,
    pub size: (u32, u32),
    path: PathBuf,
    c: Arc<Ctl>,
    s: Arc<Shared>,
    facts: Facts,
    /// У музыки картинки нет, и всё, что для неё нужно, не создаётся.
    handle: Option<Surface>,
    /// Сведения о файле уже прочитаны.
    known: bool,
    voice: Voice,
    /// Сюда кладут следующий трек; после перемотки место новое.
    next: ff::Queue,
    track: usize,
    paused: bool,
    volume: f32,
    rate: f64,
    delay: f64,
    /// Первый кадр ещё не показан.
    fresh: bool,
    /// После покадрового шага звук стоит не там, где картинка.
    stepped: bool,
    asleep: bool,
}

impl Own {
    /// screen: чем декодировать и рисовать картинку; None: только звук.
    pub fn open(screen: Option<(&IMFDXGIDeviceManager, &ID3D11Device)>, hwnd: HWND, msg: u32, id: u32, path: &Path, delay: f64, look: Show) -> Result<Own> {
        let hwnd = hwnd.0 as isize;
        let c = Arc::new(Ctl {
            hwnd,
            msg,
            id,
            o: Mutex::new(Orders { look, ..Orders::default() }),
            bell: Condvar::new(),
            facts: Mutex::default(),
            seeking: AtomicBool::new(false),
            shown: AtomicU32::new(0),
            lost: AtomicU32::new(0),
        });
        let s = Arc::new(Shared::new(hwnd, msg, id, 0.0, 1.0, 1.0, true, 1, true));
        let voice = Voice::default();
        let (c2, s2, p) = (c.clone(), s.clone(), path.to_path_buf());
        // Без картинки всё как у свёрнутого окна: потока видео будто нет.
        let asleep = screen.is_none();
        let handle = if let Some((manager, dev)) = screen {
            // Поверхность общая с окном: в неё рисует поток картинки, а показывает DirectComposition.
            let handle = Surface(unsafe { DCompositionCreateSurfaceHandle(3, None)? });
            let pass = Pass((manager.clone(), dev.clone(), Surface(handle.again()?)));
            std::thread::spawn(move || {
                let _com = Com::new();
                let Pass((manager, dev, handle)) = { pass };
                if film(&c2, s2, &p, &manager, &dev, handle.0).is_err() && !c2.o.lock().unwrap().quit {
                    let lost = unsafe { dev.GetDeviceRemovedReason().is_err() };
                    c2.post(if lost { MF_MEDIA_ENGINE_EVENT_RESOURCELOST.0 } else { MF_MEDIA_ENGINE_EVENT_ERROR.0 });
                }
                c2.seeking.store(false, Relaxed);
            });
            Some(handle)
        } else {
            let v = voice.clone();
            std::thread::spawn(move || {
                let _com = Com::new();
                if tune(&c2, &p, &v).is_err() {
                    c2.post(MF_MEDIA_ENGINE_EVENT_ERROR.0);
                }
            });
            None
        };
        Ok(Own { id, size: (0, 0), path: path.into(), c, s, facts: Facts::default(), handle, known: false, voice, next: ff::Queue::default(), track: 0, paused: true, volume: 1.0, rate: 1.0, delay, fresh: true, stepped: false, asleep })
    }

    pub fn on_metadata(&mut self) {
        let new = !std::mem::replace(&mut self.known, true);
        self.facts = self.c.facts.lock().unwrap().clone();
        self.size = self.facts.size;
        if new {
            self.track = self.facts.first;
            self.renew(0.0, None);
            self.c.tell(|o| o.go = true);
        }
    }

    /// Новые часы и новый звук с места at. seek: картинку тоже перемотать, и быстро ли.
    fn renew(&mut self, at: f64, seek: Option<bool>) {
        self.s.stop.store(true, Relaxed);
        self.stepped = false;
        let sound = self.facts.sounds.get(self.track).copied();
        let film = self.handle.is_some();
        let s = Arc::new(Shared::new(self.c.hwnd, self.c.msg, self.id, at, self.rate, self.volume, self.paused, 1 + sound.is_some() as u32, film && (seek.is_some() || self.fresh)));
        s.len.store(self.facts.duration.to_bits(), Relaxed);
        self.fresh = false;
        s.mf.store(true, Relaxed);
        if self.asleep {
            s.hidden.store(true, Relaxed);
        }
        self.s = s.clone();
        let t = s.clone();
        self.c.tell(|o| match seek {
            Some(fast) => {
                (o.seek, o.clock) = (Some((at, fast, Some(t))), None);
            }
            None => match &mut o.seek {
                // Перемотка ещё не началась: пусть сразу идёт с новыми часами.
                Some(k) => k.2 = Some(t),
                _ => o.clock = Some(t),
            },
        });
        if let Some(n) = sound {
            let (p, rate, delay, fast, voice, edges) = (self.path.clone(), self.rate, self.delay, seek == Some(true), self.voice.clone(), self.facts.edges);
            self.next = ff::Queue::default();
            let next = (!film).then(|| self.next.clone());
            // Без картинки о конце перемотки сообщает звук.
            let answer = (!film && seek.is_some()).then(|| self.c.clone());
            std::thread::spawn(move || {
                // Полосу времени тащат: место сейчас снова сменится, звук готовить рано.
                for _ in 0..if fast { 15 } else { 0 } {
                    std::thread::sleep(Duration::from_millis(10));
                    if s.stop.load(Relaxed) {
                        return;
                    }
                }
                let _com = Com::new();
                // Прежний звук уже останавливается: дождёмся его и возьмём его чтение.
                let mut v = voice.lock().unwrap_or_else(|e| e.into_inner());
                if s.stop.load(Relaxed) {
                    return;
                }
                let with = |r: IMFSourceReader, used| {
                    let hz = if film { crate::pcm::RATE } else { frequency(&r, n) };
                    Pcm::open(&r, used, n, at, rate, delay, hz, edges).map(|pcm| (r, pcm, hz))
                };
                let old = v.take().and_then(|(r, used)| with(r.0, used).ok());
                let got = old.map_or_else(|| reader(&p, None, false).and_then(|r| with(r, false)), Ok);
                if let Some(c) = answer.filter(|_| !s.stop.load(Relaxed)) {
                    c.seeking.store(false, Relaxed);
                    c.post(MF_MEDIA_ENGINE_EVENT_SEEKED.0);
                }
                match got {
                    Ok((r, pcm, hz)) => {
                        ff::voice(s, pcm, at, rate, hz, None, next);
                        *v = Some((Pass(r), true));
                    }
                    Err(_) => {
                        let run = !s.paused.load(Relaxed);
                        s.clock.lock().unwrap().set(at, run);
                        s.done();
                    }
                };
            });
        }
    }

    /// Готовит этот трек вслед за тем, что играет prev: звук перейдёт на него сам.
    pub fn follow(&mut self, prev: &Own) {
        self.known = true;
        self.facts = self.c.facts.lock().unwrap().clone();
        self.track = self.facts.first;
        (self.volume, self.rate, self.paused, self.fresh) = (prev.volume, prev.rate, false, false);
        let Some(n) = self.facts.sounds.get(self.track).copied() else { return };
        let s = Arc::new(Shared::new(self.c.hwnd, self.c.msg, self.id, 0.0, self.rate, self.volume, false, 2, false));
        s.len.store(self.facts.duration.to_bits(), Relaxed);
        s.mf.store(true, Relaxed);
        s.hidden.store(true, Relaxed);
        self.s = s.clone();
        let (queue, voice, rate, delay, edges) = (prev.next.clone(), self.voice.clone(), self.rate, self.delay, self.facts.edges);
        self.next = queue.clone();
        std::thread::spawn(move || {
            let _com = Com::new();
            let Some((r, used)) = voice.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
            let hz = frequency(&r.0, n);
            if let Ok(mut pcm) = Pcm::open(&r.0, used, n, 0.0, rate, delay, hz, edges) {
                // Первый кусок декодируем заранее: на стыке ждать некогда.
                let mut first = vec![0u8; 9600];
                let got = std::io::Read::read(&mut pcm, &mut first).unwrap_or(0);
                first.truncate(got);
                let out = Box::new(std::io::Read::chain(std::io::Cursor::new(first), Pass(pcm)));
                *queue.lock().unwrap() = Some(ff::Follow { s, out, hz });
            }
        });
    }
    /// Звук уже перешёл на этот трек.
    pub fn going(&self) -> bool {
        self.s.sound.load(Relaxed)
    }

    /// Видео снято в HDR: ему пригодится такой экран.
    pub fn is_hdr(&self) -> bool {
        self.facts.hdr
    }
    pub fn has_video(&self) -> bool {
        self.handle.is_some()
    }
    pub fn has_audio(&self) -> bool {
        !self.facts.sounds.is_empty()
    }
    pub fn has_unknown_sound(&self) -> bool {
        self.facts.total > self.facts.sounds.len()
    }
    pub fn audio_now(&self) -> Option<usize> {
        self.has_audio().then_some(self.track)
    }
    pub fn select_audio(&mut self, n: usize, total: usize) -> bool {
        // Часть дорожек Windows не понимает: номера в списке уже другие.
        let ok = self.facts.total == total && self.facts.sounds.len() == total && n < total;
        if ok && n != self.track {
            self.track = n;
            self.renew(self.pos(), None);
        }
        ok
    }
    /// Звуковое устройство сменилось: продолжаем с того же места.
    pub fn resume_sound(&mut self) {
        self.renew(self.pos(), None);
    }
    pub fn swapchain(&self) -> Option<HANDLE> {
        self.handle.as_ref()?.again().ok()
    }
    pub fn set_size(&self, w: i32, h: i32) {
        let new = (w.max(1) as u32, h.max(1) as u32);
        if self.c.o.lock().unwrap().size != new {
            self.c.tell(|o| o.size = new);
        }
    }
    pub fn set_look(&self, l: Show) {
        self.c.tell(|o| o.look = l);
    }
    pub fn play(&mut self) {
        self.paused = false;
        if self.stepped {
            return self.renew(self.pos(), Some(false));
        }
        self.s.paused.store(false, Relaxed);
        let mut c = self.s.clock.lock().unwrap();
        let t = c.now();
        c.set(t, !self.s.hold.load(Relaxed));
        drop(c);
        self.c.bell.notify_all();
        self.c.post(MF_MEDIA_ENGINE_EVENT_PLAYING.0);
    }
    pub fn pause(&mut self) {
        self.paused = true;
        self.s.paused.store(true, Relaxed);
        let mut c = self.s.clock.lock().unwrap();
        let t = c.now();
        c.set(t, false);
        drop(c);
        self.c.post(MF_MEDIA_ENGINE_EVENT_PAUSE.0);
    }
    pub fn step(&mut self) -> bool {
        if !self.paused || self.seeking() || self.handle.is_none() {
            return false;
        }
        self.stepped = true;
        self.c.tell(|o| o.step = true);
        true
    }
    /// На кадр назад. Кадры могут идти неровно, поэтому считаем не время, а сами кадры.
    pub fn back(&mut self) -> bool {
        let t = f64::from_bits(self.s.shown.load(Relaxed));
        if !self.paused || self.seeking() || self.handle.is_none() || t <= 0.0 {
            return false;
        }
        self.c.seeking.store(true, Relaxed);
        self.c.o.lock().unwrap().before = Some(t);
        self.renew((t - 0.001).max(0.0), Some(false));
        true
    }
    pub fn pos(&self) -> f64 {
        let t = self.s.clock.lock().unwrap().now();
        if self.facts.duration > 0.0 { t.min(self.facts.duration) } else { t }
    }
    pub fn duration(&self) -> f64 {
        self.facts.duration
    }
    pub fn frames(&self) -> (u32, u32) {
        (self.c.shown.load(Relaxed), self.c.lost.load(Relaxed))
    }
    pub fn seeking(&self) -> bool {
        self.c.seeking.load(Relaxed)
    }
    pub fn over(&self) -> bool {
        self.s.over()
    }
    pub fn seek(&mut self, t: f64, fast: bool) {
        self.c.seeking.store(true, Relaxed);
        self.renew(t, Some(fast));
    }
    pub fn set_delay(&mut self, d: f64) {
        self.delay = d;
        if self.has_audio() {
            self.renew(self.pos(), None);
        }
    }
    pub fn set_volume(&mut self, v: f32) {
        self.volume = v;
        self.s.volume.store(v.to_bits(), Relaxed);
    }
    pub fn set_rate(&mut self, r: f64) {
        if r != self.rate {
            self.rate = r;
            // До первых сведений о файле часов ещё нет.
            if self.known {
                self.renew(self.pos(), None);
            }
        }
    }
    /// Окно свёрнуто: картинку не декодируем, играет только звук.
    pub fn show(&mut self, on: bool) {
        if on != self.asleep || self.size.0 == 0 || self.handle.is_none() {
            return;
        }
        if on {
            self.asleep = false;
            self.s.hidden.store(false, Relaxed);
            // Звук не трогаем: картинка догоняет его сама.
            let at = self.pos() + if self.paused { 0.0 } else { 0.1 * self.rate };
            self.c.tell(|o| {
                o.asleep = false;
                if o.seek.is_none() {
                    o.seek = Some((at, false, None));
                }
            });
        } else if self.s.sound.load(Relaxed) && !self.seeking() {
            self.asleep = true;
            self.s.hidden.store(true, Relaxed);
            self.c.tell(|o| o.asleep = true);
        }
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        self.s.stop.store(true, Relaxed);
        self.c.tell(|o| o.quit = true);
    }
}

/// Открытый файл, из которого по очереди читают разными способами. Закрываем его сами.
struct Source(IMFMediaSource);

impl Drop for Source {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Shutdown();
        }
    }
}

impl Source {
    /// Сжатые кадры как есть: свой декодер не уживается с настройками для декодера Windows.
    fn plain(path: &Path) -> Result<(IMFSourceReader, Source)> {
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 1)?;
            let a = a.ok_or(Error::from(E_FAIL))?;
            a.SetUINT32(&MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, 1)?;
            let s = Source(source(path)?);
            Ok((MFCreateSourceReaderFromMediaSource(&s.0, &a)?, s))
        }
    }
    /// Тот же файл с декодером Windows: второй раз его не открываем.
    fn decoded(&self, m: &IMFDXGIDeviceManager, low: bool) -> Result<IMFSourceReader> {
        unsafe { MFCreateSourceReaderFromMediaSource(&self.0, &wants(Some(m), low, true)?) }
    }
}

/// Поток байтов, а не URL: так работают пути с '#', '%' и кириллицей.
fn bytes(path: &Path) -> Result<IMFByteStream> {
    unsafe {
        let b = MFCreateFile(MF_ACCESSMODE_READ, MF_OPENMODE_FAIL_IF_NOT_EXIST, MF_FILEFLAGS_NONE, &HSTRING::from(path))?;
        if let Ok(t) = b.cast::<IMFAttributes>() {
            let _ = t.SetString(&MF_BYTESTREAM_ORIGIN_NAME, &HSTRING::from(path));
        }
        Ok(b)
    }
}

/// Файл с картинкой: читаем сами, а если он непривычный, отдаём Windows.
fn source(path: &Path) -> Result<IMFMediaSource> {
    crate::demux::open(path, || windows(path)).map_or_else(|| windows(path), Ok)
}

/// Чтение Windows.
fn windows(path: &Path) -> Result<IMFMediaSource> {
    unsafe {
        let (mut kind, mut s) = (MF_OBJECT_TYPE::default(), None);
        let flags = MF_RESOLUTION_MEDIASOURCE.0 | MF_RESOLUTION_CONTENT_DOES_NOT_HAVE_TO_MATCH_EXTENSION_OR_MIME_TYPE.0;
        MFCreateSourceResolver()?.CreateObjectFromByteStream(&bytes(path)?, None, flags as u32, None, &mut kind, &mut s)?;
        s.ok_or(Error::from(E_FAIL))?.cast()
    }
}

/// Открывает файл для чтения. manager: декодировать видеокартой.
pub fn reader(path: &Path, manager: Option<&IMFDXGIDeviceManager>, low: bool) -> Result<IMFSourceReader> {
    unsafe { MFCreateSourceReaderFromMediaSource(&source(path)?, &wants(manager, low, false)?) }
}

#[cfg(test)]
pub fn theirs(path: &Path) -> Result<IMFSourceReader> {
    unsafe { MFCreateSourceReaderFromMediaSource(&windows(path)?, None) }
}
#[cfg(test)]
pub fn ours(path: &Path) -> Option<IMFSourceReader> {
    unsafe { MFCreateSourceReaderFromMediaSource(&crate::demux::open(path, || windows(path))?, None).ok() }
}

/// Как читать файл. keep: не закрывать его вместе с чтением.
fn wants(manager: Option<&IMFDXGIDeviceManager>, low: bool, keep: bool) -> Result<IMFAttributes> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 4)?;
        let a = a.ok_or(Error::from(E_FAIL))?;
        if let Some(m) = manager {
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, m)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        }
        if low {
            // Декодер отдаёт кадр сразу, а не копит очередь.
            a.SetUINT32(&MF_LOW_LATENCY, 1)?;
        }
        if keep {
            a.SetUINT32(&MF_SOURCE_READER_DISCONNECT_MEDIASOURCE_ON_SHUTDOWN, 1)?;
        }
        Ok(a)
    }
}

pub fn jump(r: &IMFSourceReader, t: f64) -> Result<()> {
    unsafe { r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from((t.max(0.0) * 1e7) as i64)) }
}

/// Как кадр лежит в памяти и что с ним сделать при выводе.
#[derive(Clone, Copy, PartialEq)]
struct Shape {
    /// Полный кадр декодера и его полезная часть.
    full: (u32, u32),
    part: (i32, i32, u32, u32),
    format: DXGI_FORMAT,
    color: DXGI_COLOR_SPACE_TYPE,
    tone: Tone,
    turn: u32,
    interlaced: bool,
    fps: f64,
    /// Размер для зрителя: с учётом пропорций точки и поворота.
    seen: (u32, u32),
}

fn pair(v: u64) -> (u32, u32) {
    ((v >> 32) as u32, v as u32)
}

/// Кадр от декодера Windows или от своего.
#[derive(Clone)]
enum Pix {
    Win(IMFSample),
    Own(Pic),
}

impl Pix {
    /// Сколько секунд он показывается; 0: неизвестно.
    fn len(&self) -> f64 {
        let n = match self {
            Pix::Win(s) => unsafe { s.GetSampleDuration().unwrap_or(0) },
            Pix::Own(p) => p.len,
        };
        n as f64 / 1e7
    }
}

/// own: вид кадров своего декодера; без него всё сообщает декодер Windows.
fn shape(r: &IMFSourceReader, own: Option<&Form>, fields: u8) -> Result<Shape> {
    unsafe {
        let t = r.GetCurrentMediaType(VIDEO)?;
        let n = r.GetNativeMediaType(VIDEO, 0)?;
        // Свойства записи есть то в типе декодера, то в типе самого файла.
        let look = own.map(|f| f.look).unwrap_or_default();
        let get = |k: &GUID| {
            // Что записано в самом видео, важнее записанного в файле.
            let v = match *k {
                MF_MT_YUV_MATRIX => [0, 1, 0, 0, 0, 2, 2, 3, 0, 4, 5].get(look.matrix as usize).copied().unwrap_or(0),
                MF_MT_TRANSFER_FUNCTION => if look.transfer == 16 { 15 } else if look.transfer == 18 { 16 } else { 0 },
                MF_MT_VIDEO_NOMINAL_RANGE if look.full => MFNominalRange_0_255.0 as u32,
                _ => 0,
            };
            if v > 0 { v } else { t.GetUINT32(k).or_else(|_| n.GetUINT32(k)).unwrap_or(0) }
        };
        let full = own.map_or_else(|| t.GetUINT64(&MF_MT_FRAME_SIZE).map(pair), |f| Ok(f.size))?;
        let mut part = own.map_or((0, 0, full.0, full.1), |f| f.part);
        let mut a = MFVideoArea::default();
        let b = std::slice::from_raw_parts_mut(&mut a as *mut _ as *mut u8, size_of::<MFVideoArea>());
        if own.is_none() && (t.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, b, None).is_ok() || n.GetBlob(&MF_MT_MINIMUM_DISPLAY_APERTURE, b, None).is_ok()) {
            let (x, y, w, h) = (a.OffsetX.value as i32, a.OffsetY.value as i32, a.Area.cx as u32, a.Area.cy as u32);
            if w > 0 && h > 0 && x >= 0 && y >= 0 && x as u32 + w <= full.0 && y as u32 + h <= full.1 {
                part = (x, y, w, h);
            }
        }
        let ten = own.map_or(t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_P010, |f| f.ten);
        let (wide, hd) = match get(&MF_MT_YUV_MATRIX) {
            1 => (false, true),
            2 | 3 => (false, false),
            4 | 5 => (true, true),
            _ => (false, part.3.min(part.2) >= 720),
        };
        let pc = get(&MF_MT_VIDEO_NOMINAL_RANGE) == MFNominalRange_0_255.0 as u32;
        let tone = match get(&MF_MT_TRANSFER_FUNCTION) {
            15 => {
                // Самое яркое место, а если не записано, яркость экрана, на котором готовили фильм.
                let p = [MF_MT_MAX_LUMINANCE_LEVEL, MF_MT_MAX_MASTERING_LUMINANCE].iter().map(get).find(|v| *v > 0).or(own.and_then(|f| f.light));
                Tone::Pq(p.unwrap_or(1000) as f32)
            }
            16 => Tone::Hlg,
            _ if wide => Tone::Wide,
            _ => Tone::Sdr,
        };
        let color = match tone {
            // Полный диапазон здесь не бывает у настоящих файлов и драйверу незнаком.
            Tone::Pq(_) | Tone::Hlg | Tone::Wide if pc => return Err(MF_E_INVALIDMEDIATYPE.into()),
            Tone::Pq(_) | Tone::Hlg | Tone::Wide => crate::yuv::HDR,
            Tone::Sdr => match (hd, pc) {
                (true, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
                (true, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
                (false, false) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
                (false, true) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
            },
        };
        let turn = get(&MF_MT_VIDEO_ROTATION) % 360 / 90;
        let (px, py) = t.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO).or_else(|_| n.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO)).map(pair).unwrap_or((1, 1));
        let (px, py) = if look.sar.0 > 0 && look.sar.1 > 0 && look.sar != (1, 1) { look.sar } else { (px, py) };
        let mut seen = (part.2, part.3);
        if px > 0 && py > 0 {
            seen.0 = ((part.2 as u64 * px as u64 + py as u64 / 2) / py as u64).max(1) as u32;
        }
        if turn % 2 == 1 {
            seen = (seen.1, seen.0);
        }
        let (a, b) = t.GetUINT64(&MF_MT_FRAME_RATE).or_else(|_| n.GetUINT64(&MF_MT_FRAME_RATE)).map(pair).unwrap_or((25, 1));
        let fps = if a > 0 && b > 0 { (a as f64 / b as f64).clamp(1.0, 1000.0) } else { 25.0 };
        let mode = get(&MF_MT_INTERLACE_MODE);
        Ok(Shape {
            full,
            part,
            format: if ten { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 },
            color,
            tone,
            turn,
            interlaced: match fields {
                0 => false,
                1 => own.is_none() && mode != 0 && mode != MFVideoInterlace_Progressive.0 as u32,
                _ => true,
            },
            fps,
            seen,
        })
    }
}

struct Mid {
    from: ID3D11ShaderResourceView,
    to: ID3D11RenderTargetView,
}

/// Текстуры для шейдеров: что вышло из видеопроцессора и то, через что картинка идёт дальше.
struct Mids {
    first: Mid,
    /// Готова ширина, готовы ширина и высота; есть, когда размер меняем сами.
    wide: Option<Mid>,
    sized: Option<Mid>,
    /// Размер кадра в first.
    size: (u32, u32),
}

/// Соседние кадры для разбора чересстрочного видео на поля.
#[derive(Default)]
struct Near<'a> {
    past: Option<&'a Pix>,
    next: Option<&'a Pix>,
    /// Второе поле того же кадра.
    second: bool,
}

/// Рисует кадр декодера в поверхность окна.
struct Screen {
    dev: ID3D11Device,
    lock: ID3D11Multithread,
    dc: ID3D11DeviceContext,
    vd: ID3D11VideoDevice,
    vc: ID3D11VideoContext1,
    swap: IDXGISwapChain1,
    size: (u32, u32),
    to: Option<ID3D11VideoProcessorOutputView>,
    vp: Option<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor, Shape, (u32, u32))>,
    /// Промежуточная картинка для шейдера: есть, только когда она нужна.
    mid: Option<Mids>,
    /// Что было выбрано, когда готовили текстуры.
    way: (bool, u8),
    back: Option<ID3D11RenderTargetView>,
    shader: Option<Shader>,
    /// Окно сейчас выводит HDR.
    hdr: bool,
    no_hdr: bool,
    /// Видеокарта не успевает менять размер качественно: до смены размера окна меняет как умеет.
    heavy: bool,
    asked: u8,
    /// Сколько полей уже показано: видеокарта сверяет по нему соседей.
    count: u32,
    /// Для кадров, которые декодировал процессор.
    own: Option<ID3D11Texture2D>,
}

impl Screen {
    fn new(dev: &ID3D11Device, handle: HANDLE, size: (u32, u32)) -> Result<Screen> {
        unsafe {
            let f: IDXGIFactoryMedia = dev.cast::<IDXGIDevice>()?.GetAdapter()?.GetParent()?;
            let d = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                ..Default::default()
            };
            let swap = f.CreateSwapChainForCompositionSurfaceHandle(dev, Some(handle), &d, None)?;
            let dc = dev.GetImmediateContext()?;
            Ok(Screen { dev: dev.clone(), lock: dev.cast()?, vc: dc.cast()?, dc, vd: dev.cast()?, swap, size, to: None, vp: None, mid: None, way: (false, 0), back: None, shader: None, hdr: false, no_hdr: false, heavy: false, asked: 0, count: 0, own: None })
        }
    }

    /// Готовит преобразование цветов для кадров такого вида.
    fn fit(&mut self, k: &Shape, out: (u32, u32)) -> Result<()> {
        if self.vp.as_ref().is_some_and(|v| v.2 == *k && v.3 == out) {
            return Ok(());
        }
        unsafe {
            let rate = DXGI_RATIONAL { Numerator: (k.fps * 1000.0) as u32, Denominator: 1000 };
            let en = self.vd.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: if k.interlaced { D3D11_VIDEO_FRAME_FORMAT_INTERLACED_TOP_FIELD_FIRST } else { D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE },
                InputFrameRate: rate,
                InputWidth: k.full.0,
                InputHeight: k.full.1,
                OutputFrameRate: DXGI_RATIONAL { Numerator: rate.Numerator * (1 + k.interlaced as u32), ..rate },
                OutputWidth: out.0,
                OutputHeight: out.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let hdr = k.tone != Tone::Sdr;
            let (_, rgb) = crate::yuv::colors(k.color, hdr);
            if !en.cast::<ID3D11VideoProcessorEnumerator1>()?.CheckVideoProcessorFormatConversion(k.format, k.color, middle(hdr), rgb)?.as_bool() {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let vp = self.vd.CreateVideoProcessor(&en, 0)?;
            let vc = &self.vc;
            // «Улучшения» драйвера меняют цвета.
            vc.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            vc.VideoProcessorSetStreamColorSpace1(&vp, 0, k.color);
            vc.VideoProcessorSetOutputColorSpace1(&vp, rgb);
            let (x, y, w, h) = k.part;
            vc.VideoProcessorSetStreamSourceRect(&vp, 0, true, Some(&RECT { left: x, top: y, right: x + w as i32, bottom: y + h as i32 }));
            vc.VideoProcessorSetStreamRotation(&vp, 0, k.turn > 0, D3D11_VIDEO_PROCESSOR_ROTATION(k.turn as i32));
            // Выход мог остаться от прежнего преобразования.
            (self.to, self.mid) = (None, None);
            self.vp = Some((en, vp, *k, out));
        }
        Ok(())
    }

    /// Текстура с кадром и номер слоя в ней.
    fn texture(&mut self, s: &Pix, k: &Shape) -> Result<(ID3D11Texture2D, u32)> {
        let s = match s {
            Pix::Own(p) => return Ok((p.tex.clone(), p.slot.layer())),
            Pix::Win(s) => s,
        };
        unsafe {
            if let Ok(b) = s.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>() {
                let mut p = std::ptr::null_mut();
                b.GetResource(&ID3D11Texture2D::IID, &mut p)?;
                return Ok((ID3D11Texture2D::from_raw(p), b.GetSubresourceIndex()?));
            }
            if self.own.is_none() {
                let d = D3D11_TEXTURE2D_DESC {
                    Width: k.full.0,
                    Height: k.full.1,
                    MipLevels: 1,
                    ArraySize: 1,
                    Format: k.format,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Usage: D3D11_USAGE_DEFAULT,
                    BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                    ..Default::default()
                };
                self.dev.CreateTexture2D(&d, None, Some(&mut self.own))?;
            }
            let t = self.own.clone().ok_or(Error::from(E_FAIL))?;
            let b = s.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut n))?;
            let row = k.full.0 * if k.format == DXGI_FORMAT_P010 { 2 } else { 1 };
            let ok = n as u64 >= row as u64 * k.full.1 as u64 * 3 / 2;
            if ok {
                self.dc.UpdateSubresource(&t, 0, None, p as _, row, row * k.full.1);
            }
            b.Unlock()?;
            if ok { Ok((t, 0)) } else { Err(E_FAIL.into()) }
        }
    }

    fn show(&mut self, s: &Pix, near: Near, k: &Shape, (size, look): ((u32, u32), Show)) -> Result<()> {
        unsafe {
            self.lock.Enter();
            let r = self.draw(s, near, k, size, look);
            self.lock.Leave();
            r
        }
    }

    /// Переводит окно на вывод HDR10 или обратно. На экране без HDR остаётся обычный вывод.
    fn turn_hdr(&mut self, on: bool, k: &Shape) -> Result<()> {
        if on == self.hdr || on && self.no_hdr {
            return Ok(());
        }
        unsafe {
            let w: IDXGISwapChain4 = self.swap.cast()?;
            if on && w.CheckColorSpaceSupport(DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020)? & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32 == 0 {
                self.no_hdr = true;
                return Ok(());
            }
            (self.to, self.mid, self.back) = (None, None, None);
            self.dc.ClearState();
            let (format, color) = if on { (DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020) } else { (DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709) };
            self.swap.ResizeBuffers(0, self.size.0, self.size.1, format, DXGI_SWAP_CHAIN_FLAG(0))?;
            self.hdr = on;
            w.SetColorSpace1(color)?;
            if let Tone::Pq(peak) = k.tone && on {
                let xy = |x: f64| (x * 50000.0) as u16;
                let m = DXGI_HDR_METADATA_HDR10 {
                    RedPrimary: [xy(0.708), xy(0.292)],
                    GreenPrimary: [xy(0.170), xy(0.797)],
                    BluePrimary: [xy(0.131), xy(0.046)],
                    WhitePoint: [xy(0.3127), xy(0.3290)],
                    MaxMasteringLuminance: peak as u32,
                    MinMasteringLuminance: 50,
                    MaxContentLightLevel: peak.min(65535.0) as u16,
                    MaxFrameAverageLightLevel: 0,
                };
                let b = std::slice::from_raw_parts(&m as *const _ as *const u8, size_of_val(&m));
                let _ = w.SetHDRMetaData(DXGI_HDR_METADATA_TYPE_HDR10, Some(b));
            }
            Ok(())
        }
    }

    /// Текстура, в которую можно рисовать и из которой можно читать.
    fn layer(&self, size: (u32, u32), format: DXGI_FORMAT) -> Result<(ID3D11Texture2D, Mid)> {
        let t = texture(&self.dev, size, format, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
        let (mut from, mut to) = (None, None);
        unsafe {
            self.dev.CreateShaderResourceView(&t, None, Some(&mut from))?;
            self.dev.CreateRenderTargetView(&t, None, Some(&mut to))?;
        }
        let bad = || Error::from(E_FAIL);
        Ok((t, Mid { from: from.ok_or_else(bad)?, to: to.ok_or_else(bad)? }))
    }

    /// Готовит всё, через что пройдёт картинка. fine: нужен шейдер цвета, scale: размер меняем сами.
    fn prepare(&mut self, hdr: bool, fine: bool, scale: bool, raw: (u32, u32)) -> Result<()> {
        let back: ID3D11Texture2D = unsafe { self.swap.GetBuffer(0)? };
        let mut target = back.clone();
        if fine || scale {
            let size = if scale { raw } else { self.size };
            let (t, first) = self.layer(size, middle(hdr))?;
            let ten = DXGI_FORMAT_R10G10B10A2_UNORM;
            let wide = if scale && raw.0 != self.size.0 { Some(self.layer((self.size.0, raw.1), ten)?.1) } else { None };
            // Высота последняя: если дальше шейдер цвета, ему нужна текстура.
            let sized = if scale && fine && raw.1 != self.size.1 { Some(self.layer(self.size, ten)?.1) } else { None };
            unsafe { self.dev.CreateRenderTargetView(&back, None, Some(&mut self.back))? };
            self.mid = Some(Mids { first, wide, sized, size });
            if self.shader.is_none() {
                self.shader = Some(Shader::new(&self.dev)?);
            }
            target = t;
        }
        let Some((en, ..)) = &self.vp else { return Err(E_FAIL.into()) };
        let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
        unsafe { self.vd.CreateVideoProcessorOutputView(&target, en, &d, Some(&mut self.to)) }
    }

    fn draw(&mut self, s: &Pix, near: Near, k: &Shape, size: (u32, u32), look: Show) -> Result<()> {
        unsafe {
            if size.0 > 0 && size != self.size {
                (self.to, self.mid, self.back) = (None, None, None);
                self.dc.ClearState();
                self.swap.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                self.size = size;
                self.heavy = false;
            }
            if self.vp.as_ref().is_some_and(|v| v.2.full != k.full || v.2.format != k.format) {
                self.own = None;
            }
            self.turn_hdr(look.hdr && matches!(k.tone, Tone::Pq(_) | Tone::Hlg), k)?;
            let hdr = k.tone != Tone::Sdr;
            let raw = if k.turn % 2 == 1 { (k.part.3, k.part.2) } else { (k.part.2, k.part.3) };
            // Слишком большие кадры уменьшает видеокарта: иначе не успеть.
            if look.scale != self.asked {
                (self.asked, self.heavy) = (look.scale, false);
            }
            let scale = look.scale > 0 && !self.heavy && raw != self.size && raw.0 <= self.size.0 * 6 && raw.1 <= self.size.1 * 6;
            let fine = !look.tune.plain() || if self.hdr { k.tone == Tone::Hlg } else { hdr };
            self.fit(k, if scale { raw } else { self.size })?;
            let way = (fine, if scale { look.scale } else { 0 });
            if way != self.way || self.to.is_none() {
                (self.to, self.mid, self.back) = (None, None, None);
                self.way = way;
                self.prepare(hdr, fine, scale, raw)?;
            }
            let view = |w: &mut Screen, s: &Pix| -> Result<Option<ID3D11VideoProcessorInputView>> {
                let (t, n) = w.texture(s, k)?;
                let Some((en, ..)) = &w.vp else { return Err(E_FAIL.into()) };
                let mut d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
                d.Anonymous.Texture2D.ArraySlice = n;
                let mut v = None;
                w.vd.CreateVideoProcessorInputView(&t, en, &d, Some(&mut v))?;
                Ok(v)
            };
            let from = view(self, s)?;
            let field = match s {
                _ if !k.interlaced => D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                Pix::Win(s) if s.GetUINT32(&MFSampleExtension_Interlaced).unwrap_or(1) == 0 && look.fields < 2 => D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                Pix::Win(s) if s.GetUINT32(&MFSampleExtension_BottomFieldFirst).unwrap_or(0) != 0 => D3D11_VIDEO_FRAME_FORMAT_INTERLACED_BOTTOM_FIELD_FIRST,
                _ => D3D11_VIDEO_FRAME_FORMAT_INTERLACED_TOP_FIELD_FIRST,
            };
            // Соседей показываем видеокарте только в видеопамяти: кадр процессора у нас один.
            let gpu = |p: Option<&Pix>| p.filter(|p| !matches!(p, Pix::Win(s) if s.GetBufferByIndex(0).is_ok_and(|b| b.cast::<IMFDXGIBuffer>().is_err()))).cloned();
            let (mut past, mut next) = (None, None);
            if field != D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE
                && let (Some(a), Some(b)) = (gpu(near.past), gpu(near.next))
            {
                (past, next) = (view(self, &a)?, view(self, &b)?);
            }
            let Some((_, vp, ..)) = &self.vp else { return Err(E_FAIL.into()) };
            self.vc.VideoProcessorSetStreamFrameFormat(vp, 0, field);
            let both = past.is_some() as u32;
            if !near.second {
                self.count = self.count.wrapping_add(2);
            }
            let mut st = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: near.second as u32,
                InputFrameOrField: if field == D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE { 0 } else { self.count + near.second as u32 },
                PastFrames: both,
                FutureFrames: both,
                ppPastSurfaces: if both > 0 { &mut past } else { std::ptr::null_mut() },
                ppFutureSurfaces: if both > 0 { &mut next } else { std::ptr::null_mut() },
                pInputSurface: ManuallyDrop::new(from),
                ..Default::default()
            };
            let r = self.vc.VideoProcessorBlt(vp, self.to.as_ref().unwrap(), 0, std::slice::from_ref(&st));
            ManuallyDrop::drop(&mut st.pInputSurface);
            r?;
            if let (Some(m), Some(sh), Some(back)) = (&self.mid, &self.shader, &self.back) {
                let mut now = &m.first.from;
                if scale {
                    if let Some(w) = &m.wide {
                        // Высота совпала: сразу в окно или шейдеру цвета.
                        let last = !fine && m.size.1 == self.size.1;
                        sh.fit(now, if last { back } else { &w.to }, (self.size.0, m.size.1), (m.size.0, self.size.0), false, look.scale);
                        now = &w.from;
                    }
                    if m.size.1 != self.size.1 {
                        let to = m.sized.as_ref();
                        sh.fit(now, to.map_or(back, |t| &t.to), self.size, (m.size.1, self.size.1), true, look.scale);
                        now = to.map_or(now, |t| &t.from);
                    }
                }
                if fine {
                    sh.draw(now, back, self.size, look.tune, k.tone, self.hdr);
                }
            }
            self.swap.Present(0, DXGI_PRESENT(0)).ok()
        }
    }
}

/// Формат картинки между видеопроцессором и шейдером.
fn middle(hdr: bool) -> DXGI_FORMAT {
    if hdr { DXGI_FORMAT_R10G10B10A2_UNORM } else { DXGI_FORMAT_B8G8R8A8_UNORM }
}

/// Открывает картинку в родном для декодера виде: 8 или 10 бит.
fn open(path: &Path, m: &IMFDXGIDeviceManager, low: bool) -> Result<IMFSourceReader> {
    let r = reader(path, Some(m), low)?;
    pick(&r)?;
    Ok(r)
}

fn pick(r: &IMFSourceReader) -> Result<()> {
    unsafe {
        r.SetStreamSelection(ALL, false)?;
        r.SetStreamSelection(VIDEO, true)?;
        let set = |sub: &GUID| -> Result<()> {
            let t = MFCreateMediaType()?;
            t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            t.SetGUID(&MF_MT_SUBTYPE, sub)?;
            r.SetCurrentMediaType(VIDEO, None, &t)
        };
        set(&MFVideoFormat_NV12).or_else(|_| set(&MFVideoFormat_P010))?;
        // 10-битное видео в 8 бит переводит процессор. Родной вид декодер называет первым.
        let mut d = None;
        if r.cast::<IMFSourceReaderEx>()?.GetTransformForStream(VIDEO, 0, None, &mut d).is_ok()
            && let Some(d) = d
            && d.GetOutputAvailableType(0, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE)).is_ok_and(|g| g == MFVideoFormat_P010)
        {
            set(&MFVideoFormat_P010)?;
        }
    }
    Ok(())
}

/// Какой звук есть в файле и какой из него Windows умеет играть.
fn sounds(r: &IMFSourceReader, chosen: &[u32]) -> (Vec<u32>, usize, usize) {
    let (mut v, mut total, mut first) = (vec![], 0, 0);
    unsafe {
        for i in 0..64 {
            let Ok(t) = r.GetNativeMediaType(i, 0) else { break };
            if t.GetGUID(&MF_MT_MAJOR_TYPE).ok() != Some(MFMediaType_Audio) {
                continue;
            }
            total += 1;
            if crate::pcm::set(r, i, crate::pcm::RATE).is_ok() {
                if chosen.contains(&i) {
                    first = v.len();
                }
                v.push(i);
            }
        }
    }
    (v, total, first)
}

fn length(r: &IMFSourceReader) -> f64 {
    let v = unsafe { r.GetPresentationAttribute(FILE, &MF_PD_DURATION) };
    v.ok().and_then(|v| u64::try_from(&v).ok()).unwrap_or(0) as f64 / 1e7
}

/// Размер картинки сменился: сообщаем окну.
fn resized(c: &Ctl, size: (u32, u32)) {
    let mut x = c.facts.lock().unwrap();
    if x.size != size {
        x.size = size;
        drop(x);
        c.post(MF_MEDIA_ENGINE_EVENT_FORMATCHANGE.0);
    }
}

/// Сведения о музыке. Открытый файл достаётся потоку звука: второй раз его не открываем.
fn tune(c: &Ctl, path: &Path, voice: &Voice) -> Result<()> {
    let r = reader(path, None, false)?;
    let on: Vec<u32> = (0..64).filter(|i| unsafe { r.GetStreamSelection(*i).is_ok_and(|b| b.as_bool()) }).collect();
    let (list, total, first) = sounds(&r, &on);
    if list.is_empty() {
        return Err(MF_E_INVALIDMEDIATYPE.into());
    }
    let edges = crate::gapless::edges(path);
    *c.facts.lock().unwrap() = Facts { size: (0, 0), duration: (length(&r) - edges.0 - edges.1).max(0.0), sounds: list, total, hdr: false, first, edges };
    *voice.lock().unwrap_or_else(|e| e.into_inner()) = Some((Pass(r), false));
    c.post(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0);
    Ok(())
}

/// AV1, который видеокарта не умеет: декодер Windows без очереди кадров считает его одним
/// потоком и не успевает даже Full HD.
fn slow_av1(r: &IMFSourceReader, dev: &ID3D11Device) -> bool {
    let av1 = unsafe { r.GetNativeMediaType(VIDEO, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE)) }.is_ok_and(|g| g == MFVideoFormat_AV1);
    let able = || unsafe {
        let v: ID3D11VideoDevice = dev.cast().ok()?;
        (0..v.GetVideoDecoderProfileCount()).find(|i| v.GetVideoDecoderProfile(*i).is_ok_and(|g| g == D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0))
    };
    av1 && able().is_none()
}

/// Поток картинки.
fn film(c: &Ctl, mut s: Arc<Shared>, path: &Path, m: &IMFDXGIDeviceManager, dev: &ID3D11Device, handle: HANDLE) -> Result<()> {
    unsafe {
        let mut low = true;
        let (mut r, file) = Source::plain(path)?;
        // Какие дорожки файл включает сам.
        let on: Vec<u32> = (0..64).filter(|i| r.GetStreamSelection(*i).is_ok_and(|b| b.as_bool())).collect();
        // Привычное видео декодируем сами: у декодера Windows большой запас кадров.
        let mut hard = Hard::open(&r, dev);
        if hard.is_none() {
            // Взялись, но не справились: часть файла уже прочитана.
            let begun = Hard::knows(&r);
            low = !slow_av1(&r, dev);
            // Двое сразу один файл читать не могут: прежнее чтение сначала закрываем.
            drop(r);
            let again = if begun { None } else { file.decoded(m, low).ok() };
            r = again.map_or_else(|| reader(path, Some(m), low), Ok)?;
            pick(&r)?;
        }
        let mut fields = c.o.lock().unwrap().look.fields;
        let mut k = shape(&r, hard.as_ref().map(|h| &h.form), fields)?;
        let duration = length(&r);
        let (list, total, first) = sounds(&r, &on);
        *c.facts.lock().unwrap() = Facts { size: k.seen, duration, sounds: list, total, hdr: matches!(k.tone, Tone::Pq(_) | Tone::Hlg), first, edges: (0.0, 0.0) };
        c.post(MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA.0);

        let mut screen: Option<Screen> = None;
        // Кадр, который ждёт своего времени, и последний показанный: он нужен при смене размера окна.
        let mut next: Option<(Pix, f64)> = None;
        let mut last: Option<Pix> = None;
        let mut drawn = ((0, 0), Show::default());
        // Чересстрочное: кадр после next, кадр перед показанным и ждёт ли своего часа второе поле.
        let (mut ahead, mut past, mut second): (Option<(Pix, f64)>, Option<Pix>, bool) = (None, None, false);
        // Куда перематываем; кадры раньше этого места пропускаем.
        // Кадры до нуля в файле бывают: они нужны только декодеру.
        let mut aim: Option<(f64, bool)> = Some((0.0, false));
        let mut answer = false;
        let (mut end, mut told, mut prev, mut late_run) = (false, false, -1.0, 0);
        // Сколько кадров пропущено почти подряд.
        let mut drag = 0.0;
        // Шаг назад: время кадра, перед которым надо остановиться, и кандидат.
        let (mut before, mut held): (Option<f64>, Option<(Pix, f64)>) = (None, None);
        let nap = |o: MutexGuard<Orders>, ms: u64| drop(c.bell.wait_timeout(o, Duration::from_millis(ms)));
        loop {
            let mut o = c.o.lock().unwrap();
            if o.quit {
                return Ok(());
            }
            if !o.go {
                drop(c.bell.wait(o));
                continue;
            }
            if let Some(n) = o.clock.take() {
                s = n;
                s.hold.store(aim.is_some(), Relaxed);
                told = false;
            }
            if let Some((t, fast, n)) = o.seek.take() {
                before = o.before.take();
                drop(o);
                answer |= n.is_some();
                s = n.unwrap_or(s);
                (next, ahead, past, second) = (None, None, None, false);
                last = last.filter(|_| before.is_none());
                jump(&r, before.map_or(t, |b| (b - 0.002).max(0.0)))?;
                if let Some(h) = &mut hard {
                    h.flush();
                }
                (aim, end, told, prev, late_run) = (Some((t, fast)), false, false, -1.0, 0);
                continue;
            }
            if o.asleep {
                (next, last, ahead, past, second) = (None, None, None, None, false);
                drop(c.bell.wait(o));
                continue;
            }
            let (size, step) = ((o.size, o.look), std::mem::take(&mut o.step));
            if step && std::mem::take(&mut second) {
                // Шагаем целыми кадрами.
                next = None;
                o.step = true;
                continue;
            }
            drop(o);
            if size.1.fields != fields {
                fields = size.1.fields;
                k = shape(&r, hard.as_ref().map(|h| &h.form), fields)?;
            }
            if size.0.0 == 0 {
                nap(c.o.lock().unwrap(), 20);
                continue;
            }
            if size != drawn
                && let (Some(l), Some(w)) = (&last, &mut screen)
            {
                w.show(l, Near::default(), &k, size)?;
                drawn = size;
            }
            if next.is_none() && !k.interlaced {
                next = ahead.take();
            }
            if next.is_none()
                && !end
                && let Some(h) = &mut hard
            {
                let old = h.form;
                match h.next(&r) {
                    Ok(p) => {
                        if h.form != old {
                            k = shape(&r, Some(&h.form), fields)?;
                            resized(c, k.seen);
                        }
                        end = p.is_none();
                        next = p.map(|p| {
                            let ts = p.ts as f64 / 1e7;
                            (Pix::Own(p), ts)
                        });
                    }
                    Err(_) => {
                        // Дальше видео непривычное: с этого места продолжит декодер Windows.
                        (hard, last, second) = (None, None, false);
                        let t = s.clock.lock().unwrap().now();
                        r = open(path, m, low)?;
                        k = shape(&r, None, fields)?;
                        resized(c, k.seen);
                        jump(&r, t)?;
                        aim = aim.or(Some((t, false)));
                        continue;
                    }
                }
            } else if next.is_none() && !end {
                let (mut f, mut ts, mut got) = (0, 0, None);
                r.ReadSample(VIDEO, 0, None, Some(&mut f), Some(&mut ts), Some(&mut got))?;
                if f & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err(E_FAIL.into());
                }
                if f & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0) as u32 != 0 {
                    k = shape(&r, None, fields)?;
                    resized(c, k.seen);
                }
                end = f & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
                if let Some(x) = got {
                    let ts = ts as f64 / 1e7;
                    if low && ts < prev - EPS {
                        // Без очереди этот декодер путает порядок кадров: открываем файл обычным способом.
                        low = false;
                        let t = s.clock.lock().unwrap().now();
                        r = open(path, m, false)?;
                        jump(&r, t)?;
                        (aim, end, prev) = (Some((t, false)), false, -1.0);
                        continue;
                    }
                    prev = ts;
                    next = Some((Pix::Win(x), ts));
                }
                if k.interlaced && aim.is_none() && (next.is_some() || end) {
                    // Показываем на кадр позже, чем прочли: гребёнку убирают по соседям.
                    next = std::mem::replace(&mut ahead, next.take());
                    if next.is_none() && ahead.is_some() {
                        continue;
                    }
                }
            } else if next.is_none() {
                next = ahead.take();
            }
            // Первый кадр после перемотки показываем сразу.
            if let (Some((t, _)), Some(b)) = (aim, before) {
                match next.take_if(|n| n.1 < b - EPS) {
                    Some(n) => {
                        held = Some(n);
                        continue;
                    }
                    None if next.is_none() && !end => continue,
                    // Дошли до прежнего кадра: показываем тот, что был перед ним.
                    None => {
                        // Прежний пригодится следующим.
                        if held.is_some() {
                            ahead = next.take();
                            next = held.take();
                        }
                        (aim, before) = (Some((t, true)), None);
                    }
                }
            }
            if let Some((t, fast)) = aim {
                let ready = match &next {
                    Some((x, ts)) => fast || ts + Some(x.len()).filter(|d| *d > 0.0).unwrap_or(1.0 / k.fps).max(0.001) > t + EPS,
                    None => false,
                };
                if ready {
                    let (x, ts) = next.take().unwrap();
                    let w = match &mut screen {
                        Some(w) => w,
                        None => screen.insert(Screen::new(dev, handle, size.0)?),
                    };
                    w.show(&x, Near::default(), &k, size)?;
                    (last, drawn) = (Some(x), size);
                    c.shown.fetch_add(1, Relaxed);
                    s.shown.store(ts.to_bits(), Relaxed);
                } else if next.is_some() {
                    // Место в конце файла может оказаться после последнего кадра: тогда покажем его.
                    last = next.take().map(|n| n.0);
                    drawn = ((0, 0), Show::default());
                    continue;
                } else if !end {
                    continue;
                } else if let Some(l) = last.as_ref().filter(|_| drawn != size) {
                    let w = match &mut screen {
                        Some(w) => w,
                        None => screen.insert(Screen::new(dev, handle, size.0)?),
                    };
                    w.show(l, Near::default(), &k, size)?;
                    drawn = size;
                }
                aim = None;
                if s.hold.load(Relaxed) && s.alone() {
                    // Без звука часы запускаем сами.
                    let run = !s.paused.load(Relaxed);
                    s.clock.lock().unwrap().set(t, run);
                }
                s.hold.store(false, Relaxed);
                if std::mem::take(&mut answer) {
                    c.seeking.store(false, Relaxed);
                    c.post(MF_MEDIA_ENGINE_EVENT_SEEKED.0);
                } else {
                    c.post(MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY.0);
                }
                continue;
            }
            let Some((_, ts)) = &next else {
                if !std::mem::replace(&mut told, true) {
                    s.done();
                }
                let o = c.o.lock().unwrap();
                if o.seek.is_none() && o.clock.is_none() && !o.quit && (o.size, o.look) == size && !o.asleep {
                    drop(c.bell.wait(o));
                }
                continue;
            };
            let ts = *ts;
            let (now, run, rate) = {
                let g = s.clock.lock().unwrap();
                (g.now(), g.running(), g.rate())
            };
            let d = ts - now - EARLY * rate;
            if step {
                s.clock.lock().unwrap().set(ts, false);
            } else if !run {
                let o = c.o.lock().unwrap();
                if o.seek.is_none() && o.clock.is_none() && !o.quit && !o.step && (o.size, o.look) == size && !o.asleep {
                    // На паузе спим, пока не позовут; иначе часы вот-вот запустит звук.
                    nap(o, if s.paused.load(Relaxed) { 1000 } else { 5 });
                }
                continue;
            } else if d > 0.02 {
                let o = c.o.lock().unwrap();
                if o.seek.is_none() && o.clock.is_none() && !o.quit && (o.size, o.look) == size && !o.asleep {
                    nap(o, (((d - 0.016) / rate * 1000.0) as u64).clamp(1, 100));
                }
                continue;
            } else if d > 0.001 {
                std::thread::sleep(Duration::from_secs_f64(d / rate));
            } else if -d > 0.08 && late_run < 7 {
                late_run += 1;
                drag += 1.0;
                if drag > 6.0 && let Some(w) = &mut screen {
                    w.heavy = true;
                }
                let lost = c.lost.fetch_add(1, Relaxed);
                (next, second) = (None, false);
                if low && hard.is_none() && lost > 20 {
                    // Процессор не успевает одним потоком: с очередью кадров декодер займёт все ядра.
                    low = false;
                    r = open(path, m, false)?;
                    k = shape(&r, None, fields)?;
                    jump(&r, now)?;
                    (last, ahead, past, aim, prev, late_run) = (None, None, None, Some((now, false)), -1.0, 0);
                }
                continue;
            }
            late_run = 0;
            drag = f64::max(drag - 0.1, 0.0);
            let (x, _) = next.take().unwrap();
            let fields = k.interlaced && !step;
            if let Some(w) = &mut screen {
                let near = if fields { Near { past: past.as_ref(), next: ahead.as_ref().map(|a| &a.0), second } } else { Near::default() };
                w.show(&x, near, &k, size)?;
            }
            if fields && !second {
                let half = Some(x.len()).filter(|d| *d > 0.0).unwrap_or(1.0 / k.fps) / 2.0;
                (next, second) = (Some((x.clone(), ts + half)), true);
            } else {
                second = false;
                past = k.interlaced.then(|| x.clone());
            }
            (last, drawn) = (Some(x), size);
            c.shown.fetch_add(1, Relaxed);
            s.shown.store(ts.to_bits(), Relaxed);
            if step {
                // Окно обновит время и субтитры.
                c.post(EV_STEP);
            }
        }
    }
}

/// Свои события: у Media Foundation таких номеров нет.
pub const EV_STEP: i32 = 9001;
pub const EV_SOUND: i32 = 9002;
pub const EV_SOON: i32 = 9005;
pub const EV_BUSY: i32 = 9006;
