//! Источник для Media Foundation, который сам читает MKV и MP4: по одному кадру и только тогда,
//! когда его просят. Сведения о дорожках даёт Windows, поэтому декодеры и всё остальное работают
//! как с её чтением. Непривычный файл целиком достаётся Windows.

use std::fs::File;
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicI32, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::*;

/// Больше сжатый кадр не бывает: длиннее только в испорченном файле.
const HUGE: u32 = 128 << 20;

/// Где лежит сжатый кадр. Время в единицах по 100 нс.
#[derive(Debug, Clone, Copy)]
pub struct Packet {
    pub at: u64,
    pub size: u32,
    pub key: bool,
    pub ts: i64,
    pub len: i64,
}

pub trait Cursor: Send {
    fn next(&mut self) -> io::Result<Option<Packet>>;
    /// Дальше next отдаёт кадры с последнего ключевого не позже t.
    fn seek(&mut self, t: i64) -> io::Result<()>;
}

pub struct Track {
    pub kind: GUID,
    /// Что добавить перед ключевыми кадрами: настройки декодера.
    pub lead: Vec<u8>,
    /// Части кадра начинаются с длины: Windows ждёт вместо неё метку.
    pub nal: bool,
    /// Общее начало, вырезанное из всех кадров.
    pub strip: Vec<u8>,
    pub cursor: Box<dyn Cursor>,
}

/// Чтение файла через маленькое окно.
pub struct Disk {
    f: Arc<File>,
    pub size: u64,
    win: Vec<u8>,
    from: u64,
    room: usize,
}

impl Disk {
    pub fn new(f: &Arc<File>, room: usize) -> io::Result<Disk> {
        Ok(Disk { size: f.metadata()?.len(), f: f.clone(), win: vec![], from: 0, room })
    }
    pub fn again(&self, room: usize) -> Disk {
        Disk { f: self.f.clone(), size: self.size, win: vec![], from: 0, room }
    }
    pub fn read(&self, mut at: u64, mut b: &mut [u8]) -> io::Result<()> {
        while !b.is_empty() {
            match self.f.seek_read(b, at) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => (at, b) = (at + n as u64, &mut b[n..]),
                Err(e) if e.raw_os_error() == Some(ERROR_HANDLE_EOF.0 as i32) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }
    /// До n байтов с места at; у конца файла меньше.
    pub fn peek(&mut self, at: u64, n: usize) -> io::Result<&[u8]> {
        let n = n.min(self.size.saturating_sub(at) as usize);
        if at < self.from || at + n as u64 > self.from + self.win.len() as u64 {
            let mut w = std::mem::take(&mut self.win);
            w.resize(n.max(self.room).min(self.size.saturating_sub(at) as usize), 0);
            self.read(at, &mut w)?;
            (self.win, self.from) = (w, at);
        }
        let i = (at - self.from) as usize;
        Ok(if n == 0 { &[] } else { &self.win[i..i + n] })
    }
}

/// Подгрузка вперёд для медленных дисков и сети: читает файл в кэш Windows, а прочитанное выбрасывает.
/// Память плеера не растёт, а Windows отдаёт этот кэш другим программам по первой просьбе.
struct Ahead(Arc<(Mutex<(u64, bool)>, Condvar)>);

impl Ahead {
    const ROOM: u64 = 32 << 20;
    /// Дольше этого кадр ждать нельзя: запас уже показанных на исходе.
    const SLOW: Duration = Duration::from_millis(30);

    fn new(f: &Arc<File>, at: u64) -> Ahead {
        let a = Arc::new((Mutex::new((at, false)), Condvar::new()));
        let (f, to) = (f.clone(), a.clone());
        std::thread::spawn(move || {
            let mut b = vec![0; 256 << 10];
            let mut done = at;
            loop {
                let mut g = lock(&to.0);
                loop {
                    if g.1 {
                        return;
                    }
                    if done < g.0 || done > g.0 + Ahead::ROOM * 2 {
                        done = g.0;
                    }
                    if done < g.0 + Ahead::ROOM {
                        break;
                    }
                    g = to.1.wait(g).unwrap_or_else(|e| e.into_inner());
                }
                drop(g);
                match f.seek_read(&mut b, done) {
                    Ok(n) if n > 0 => done += n as u64,
                    // Конец файла или диск пропал: об этом скажет само чтение.
                    _ => done += Ahead::ROOM,
                }
            }
        });
        Ahead(a)
    }
    fn go(&self, at: u64) {
        lock(&self.0.0).0 = at;
        self.0.1.notify_one();
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        lock(&self.0.0).1 = true;
        self.0.1.notify_one();
    }
}

/// Число, старшие байты впереди.
pub fn num_be(b: &[u8]) -> u64 {
    b.iter().fold(0, |v, x| v << 8 | *x as u64)
}

pub fn is_video(k: &GUID) -> bool {
    [MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_AV1, MFVideoFormat_VP90, MFVideoFormat_VP80].contains(k)
}

/// Настройки декодера в том виде, в каком они бывают в самом потоке, и нужны ли метки вместо длин.
/// None: такой записи не понимаем.
pub fn lead(kind: &GUID, private: &[u8]) -> Option<(Vec<u8>, bool)> {
    let mut out = vec![];
    let mut take = |b: &mut &[u8], n: usize, keep: bool| {
        for _ in 0..n {
            let len = num_be(b.get(..2)?) as usize;
            let part = b.get(2..2 + len)?;
            if keep {
                out.extend([0, 0, 0, 1]);
                out.extend(part);
            }
            *b = &b[2 + len..];
        }
        Some(())
    };
    // Длина записана четырьмя байтами: столько же занимает метка.
    if *kind == MFVideoFormat_H264 {
        if private.get(4)? & 3 != 3 {
            return None;
        }
        let mut b = private.get(6..)?;
        take(&mut b, (private[5] & 31) as usize, true)?;
        let n = *b.first()? as usize;
        take(&mut &b[1..], n, true)?;
        return Some((out, true));
    }
    if *kind == MFVideoFormat_HEVC {
        if private.get(21)? & 3 != 3 {
            return None;
        }
        let mut b = private.get(23..)?;
        for _ in 0..private[22] {
            let (kind, n) = (b.first()? & 63, num_be(b.get(1..3)?) as usize);
            b = &b[3..];
            // Нужны только настройки: примечания есть и в самих кадрах.
            take(&mut b, n, (32..=34).contains(&kind))?;
        }
        return Some((out, true));
    }
    if *kind == MFAudioFormat_FLAC {
        out.extend(private);
    }
    if *kind == MFVideoFormat_AV1 {
        out.extend(private.get(4..).unwrap_or(&[]));
    }
    Some((out, false))
}

fn fault(e: io::Error) -> Error {
    e.raw_os_error().map_or(MF_E_INVALID_FILE_FORMAT, |c| WIN32_ERROR(c as u32).to_hresult()).into()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Наше чтение файла; None: пусть читает Windows. theirs: сведения о дорожках от неё.
pub fn open(path: &Path, theirs: impl FnOnce() -> Result<IMFMediaSource>) -> Option<IMFMediaSource> {
    // Читаем подряд: Windows сама подготовит следующий кусок в своём кэше, он в память плеера не входит.
    const SEQUENTIAL: u32 = 0x0800_0000;
    let f = Arc::new(std::fs::OpenOptions::new().read(true).custom_flags(SEQUENTIAL).open(path).ok()?);
    let mut b = [0; 8];
    f.seek_read(&mut b, 0).ok()?;
    let tracks = match &b {
        [0x1A, 0x45, 0xDF, 0xA3, ..] => crate::mkv::open(&f)?,
        [_, _, _, _, k @ ..] if [b"ftyp", b"moov", b"mdat", b"free", b"wide", b"skip"].contains(&k) => crate::mp4::open(&f)?,
        _ => return None,
    };
    if !tracks.iter().any(|t| is_video(&t.kind)) {
        return None;
    }
    let s = theirs().ok()?;
    let r = wrap(&f, tracks, &s);
    unsafe {
        let _ = s.Shutdown();
    }
    r
}

fn wrap(f: &Arc<File>, tracks: Vec<Track>, s: &IMFMediaSource) -> Option<IMFMediaSource> {
    unsafe {
        let pd = s.CreatePresentationDescriptor().ok()?;
        let mut left: Vec<Option<Track>> = tracks.into_iter().map(Some).collect();
        let (mut list, mut chosen) = (vec![], vec![]);
        for i in 0..pd.GetStreamDescriptorCount().ok()? {
            let (mut on, mut sd) = (BOOL(0), None);
            pd.GetStreamDescriptorByIndex(i, &mut on, &mut sd).ok()?;
            let sd: IMFStreamDescriptor = sd?;
            let h = sd.GetMediaTypeHandler().ok()?;
            let kind = h.GetMediaTypeByIndex(0).ok()?.GetGUID(&MF_MT_SUBTYPE).ok()?;
            let n = left.iter().position(|t| t.as_ref().is_some_and(|t| t.kind == kind))?;
            list.push((sd, kind, left[n].take()?));
            chosen.push(on.as_bool());
        }
        // Дорожек этого вида у нас больше: неизвестно, какие из них назвала Windows.
        if list.is_empty() || left.iter().flatten().any(|t| list.iter().any(|l| l.1 == t.kind)) {
            return None;
        }
        let q = MFCreateEventQueue().ok()?;
        let live = Arc::new(AtomicI32::new(0));
        let mut streams = vec![];
        for (sd, _, track) in list {
            let h = sd.GetMediaTypeHandler().ok()?;
            let types: Vec<Option<IMFMediaType>> = (0..h.GetMediaTypeCount().ok()?).map(|i| h.GetMediaTypeByIndex(i).ok()).collect();
            let new = MFCreateStreamDescriptor(sd.GetStreamIdentifier().ok()?, &types).ok()?;
            sd.CopyAllItems(&new).ok()?;
            new.GetMediaTypeHandler().ok()?.SetCurrentMediaType(types.first()?.as_ref()?).ok()?;
            streams.push(ComObject::new(Stream { q: MFCreateEventQueue().ok()?, film: q.clone(), live: live.clone(), sd: new, d: Disk::new(f, 0).ok()?, st: Mutex::new(Flow { track, on: false, met: false, end: false, first: true, held: None, ahead: None }), src: Mutex::new(None) }));
        }
        let new = MFCreatePresentationDescriptor(Some(&streams.iter().map(|s| Some(s.sd.clone())).collect::<Vec<_>>())).ok()?;
        pd.CopyAllItems(&new).ok()?;
        for (i, on) in chosen.into_iter().enumerate() {
            if on { new.SelectStream(i as u32) } else { new.DeselectStream(i as u32) }.ok()?;
        }
        let own: IMFMediaSource = Source { q, live, pd: new, st: Mutex::new(State { streams: streams.clone(), begun: false, dead: false }) }.into();
        for s in &streams {
            *lock(&s.src) = Some(own.clone());
        }
        Some(own)
    }
}

struct Flow {
    track: Track,
    on: bool,
    /// О дорожке уже сообщали.
    met: bool,
    end: bool,
    /// Первый кадр после перемотки.
    first: bool,
    /// Прочитан, но ещё не отдан.
    held: Option<Packet>,
    /// Появляется, когда диск хоть раз не успел.
    ahead: Option<Ahead>,
}

// Объекты Media Foundation можно передавать между потоками, а всё изменяемое закрыто замком.
unsafe impl Send for Stream {}
unsafe impl Sync for Stream {}
unsafe impl Send for Source {}
unsafe impl Sync for Source {}

#[implement(IMFMediaStream)]
struct Stream {
    q: IMFMediaEventQueue,
    /// События всего файла и сколько дорожек ещё не кончилось.
    film: IMFMediaEventQueue,
    live: Arc<AtomicI32>,
    sd: IMFStreamDescriptor,
    d: Disk,
    st: Mutex<Flow>,
    /// Кольцо ссылок размыкает Shutdown.
    src: Mutex<Option<IMFMediaSource>>,
}

impl Stream {
    fn sample(&self, f: &mut Flow) -> Result<Option<IMFSample>> {
        let t = &mut f.track;
        let began = Instant::now();
        let Some(mut p) = f.held.take().map_or_else(|| t.cursor.next(), |p| Ok(Some(p))).map_err(fault)? else { return Ok(None) };
        let mut lead = if p.key { &t.lead[..] } else { &[] };
        let mut strip = &t.strip[..];
        if t.kind == MFAudioFormat_FLAC && !lead.is_empty() {
            // Заголовок FLAC идёт отдельным куском перед первым кадром.
            if f.first {
                f.held = Some(p);
                (p.size, p.len, strip) = (0, 0, &[]);
            } else {
                lead = &[];
            }
        }
        let skip = lead.len() + strip.len();
        let size = skip + p.size as usize;
        if p.size > HUGE || p.at + p.size as u64 > self.d.size {
            return Ok(None);
        }
        unsafe {
            let b = MFCreateMemoryBuffer(size as u32)?;
            let mut to = std::ptr::null_mut();
            b.Lock(&mut to, None, None)?;
            let d = std::slice::from_raw_parts_mut(to, size);
            d[..lead.len()].copy_from_slice(lead);
            d[lead.len()..skip].copy_from_slice(strip);
            let r = self.d.read(p.at, &mut d[skip..]);
            if r.is_ok() && t.nal {
                marks(&mut d[lead.len()..]);
            }
            b.Unlock()?;
            r.map_err(fault)?;
            match &f.ahead {
                Some(a) => a.go(p.at),
                // Первый кадр ждёт и поиска нужного места: по нему не судим.
                None if !f.first && (began.elapsed() > Ahead::SLOW || cfg!(test)) => f.ahead = Some(Ahead::new(&self.d.f, p.at)),
                None => {}
            }
            b.SetCurrentLength(size as u32)?;
            let s = MFCreateSample()?;
            s.AddBuffer(&b)?;
            s.SetSampleTime(p.ts)?;
            if p.len > 0 {
                s.SetSampleDuration(p.len)?;
            }
            if p.key {
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            if std::mem::take(&mut f.first) {
                s.SetUINT32(&MFSampleExtension_Discontinuity, 1)?;
            }
            Ok(Some(s))
        }
    }
}

/// Меняет длины частей кадра на метки начала.
fn marks(d: &mut [u8]) {
    let mut i = 0;
    while i + 4 <= d.len() {
        let n = num_be(&d[i..i + 4]) as usize;
        if n == 0 || n > d.len() - i - 4 {
            // Кадр повреждён: остальное уже не разобрать.
            break;
        }
        d[i..i + 4].copy_from_slice(&[0, 0, 0, 1]);
        i += 4 + n;
    }
}

/// Очередь событий у файла и у дорожки одинаковая.
macro_rules! events {
    ($t:ident) => {
        impl IMFMediaEventGenerator_Impl for $t {
            fn GetEvent(&self, flags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS) -> Result<IMFMediaEvent> {
                unsafe { self.q.GetEvent(flags.0) }
            }
            fn BeginGetEvent(&self, call: Ref<IMFAsyncCallback>, state: Ref<IUnknown>) -> Result<()> {
                unsafe { self.q.BeginGetEvent(call.as_ref(), state.as_ref()) }
            }
            fn EndGetEvent(&self, r: Ref<IMFAsyncResult>) -> Result<IMFMediaEvent> {
                unsafe { self.q.EndGetEvent(r.as_ref()) }
            }
            fn QueueEvent(&self, kind: u32, ext: *const GUID, hr: HRESULT, v: *const PROPVARIANT) -> Result<()> {
                unsafe { self.q.QueueEventParamVar(kind, ext, hr, v) }
            }
        }
    };
}
events!(Stream_Impl);
events!(Source_Impl);

fn tell(q: &IMFMediaEventQueue, kind: MF_EVENT_TYPE, hr: HRESULT, v: &PROPVARIANT) -> Result<()> {
    unsafe { q.QueueEventParamVar(kind.0 as u32, &GUID::zeroed(), hr, v) }
}

impl IMFMediaStream_Impl for Stream_Impl {
    fn GetMediaSource(&self) -> Result<IMFMediaSource> {
        lock(&self.src).clone().ok_or(MF_E_SHUTDOWN.into())
    }
    fn GetStreamDescriptor(&self) -> Result<IMFStreamDescriptor> {
        Ok(self.sd.clone())
    }
    fn RequestSample(&self, token: Ref<IUnknown>) -> Result<()> {
        if lock(&self.src).is_none() {
            return Err(MF_E_SHUTDOWN.into());
        }
        let mut f = lock(&self.st);
        if !f.on {
            return Err(MF_E_INVALIDREQUEST.into());
        }
        if f.end {
            return Err(MF_E_END_OF_STREAM.into());
        }
        let got = self.sample(&mut f);
        f.end = matches!(got, Ok(None));
        drop(f);
        let none = PROPVARIANT::default();
        match got {
            Ok(Some(s)) => unsafe {
                if let Some(t) = token.as_ref() {
                    s.SetUnknown(&MFSampleExtension_Token, t)?;
                }
                self.q.QueueEventParamUnk(MEMediaSample.0 as u32, &GUID::zeroed(), S_OK, &s)
            },
            Ok(None) => {
                tell(&self.q, MEEndOfStream, S_OK, &none)?;
                if self.live.fetch_sub(1, SeqCst) == 1 { tell(&self.film, MEEndOfPresentation, S_OK, &none) } else { Ok(()) }
            }
            Err(e) => tell(&self.film, MEError, e.code(), &none),
        }
    }
}

struct State {
    streams: Vec<ComObject<Stream>>,
    /// Уже запускали: следующий запуск с местом означает перемотку.
    begun: bool,
    dead: bool,
}

#[implement(IMFMediaSource)]
struct Source {
    q: IMFMediaEventQueue,
    live: Arc<AtomicI32>,
    pd: IMFPresentationDescriptor,
    st: Mutex<State>,
}

impl Source {
    fn state(&self) -> Result<MutexGuard<'_, State>> {
        Some(lock(&self.st)).filter(|s| !s.dead).ok_or(MF_E_SHUTDOWN.into())
    }
    /// Одно и то же событие файлу и всем включённым дорожкам.
    fn all(&self, film: MF_EVENT_TYPE, one: MF_EVENT_TYPE) -> Result<()> {
        let st = self.state()?;
        let none = PROPVARIANT::default();
        tell(&self.q, film, S_OK, &none)?;
        for s in st.streams.iter().filter(|s| lock(&s.st).on) {
            tell(&s.q, one, S_OK, &none)?;
        }
        Ok(())
    }
}

impl IMFMediaSource_Impl for Source_Impl {
    fn GetCharacteristics(&self) -> Result<u32> {
        drop(self.state()?);
        Ok((MFMEDIASOURCE_CAN_PAUSE.0 | MFMEDIASOURCE_CAN_SEEK.0) as u32)
    }
    fn CreatePresentationDescriptor(&self) -> Result<IMFPresentationDescriptor> {
        drop(self.state()?);
        unsafe { self.pd.Clone() }
    }
    fn Start(&self, pd: Ref<IMFPresentationDescriptor>, format: *const GUID, at: *const PROPVARIANT) -> Result<()> {
        let mut st = self.state()?;
        let pd = pd.ok()?;
        if unsafe { format.as_ref() }.is_some_and(|g| *g != GUID::zeroed()) {
            return Err(MF_E_UNSUPPORTED_TIME_FORMAT.into());
        }
        // Место не названо: продолжаем с того, где стоим.
        let to = unsafe { at.as_ref() }.filter(|v| !v.is_empty()).map(i64::try_from).transpose()?;
        let again = std::mem::replace(&mut st.begun, true) && to.is_some();
        let (mut n, mut fresh) = (0, vec![]);
        for i in 0..unsafe { pd.GetStreamDescriptorCount()? } {
            let (mut on, mut sd) = (BOOL(0), None);
            unsafe { pd.GetStreamDescriptorByIndex(i, &mut on, &mut sd)? };
            let id = unsafe { sd.ok_or(Error::from(E_INVALIDARG))?.GetStreamIdentifier()? };
            let Some(s) = st.streams.iter().find(|s| unsafe { s.sd.GetStreamIdentifier() } == Ok(id)) else { return Err(E_INVALIDARG.into()) };
            let mut f = lock(&s.st);
            f.on = on.as_bool();
            if !f.on {
                continue;
            }
            if let Some(t) = to {
                f.track.cursor.seek(t).map_err(fault)?;
                (f.end, f.first, f.held) = (false, true, None);
            }
            n += !f.end as i32;
            let kind = if std::mem::replace(&mut f.met, true) { MEUpdatedStream } else { MENewStream };
            unsafe { self.q.QueueEventParamUnk(kind.0 as u32, &GUID::zeroed(), S_OK, &s.to_interface::<IMFMediaStream>())? };
            fresh.push(s.clone());
        }
        self.live.store(n, SeqCst);
        let v = to.map_or(PROPVARIANT::default(), PROPVARIANT::from);
        tell(&self.q, if again { MESourceSeeked } else { MESourceStarted }, S_OK, &v)?;
        for s in fresh {
            tell(&s.q, if again { MEStreamSeeked } else { MEStreamStarted }, S_OK, &v)?;
        }
        Ok(())
    }
    fn Stop(&self) -> Result<()> {
        self.all(MESourceStopped, MEStreamStopped)
    }
    fn Pause(&self) -> Result<()> {
        self.all(MESourcePaused, MEStreamPaused)
    }
    fn Shutdown(&self) -> Result<()> {
        let mut st = self.state()?;
        st.dead = true;
        let streams = std::mem::take(&mut st.streams);
        drop(st);
        unsafe {
            for s in &streams {
                let _ = s.q.Shutdown();
                *lock(&s.src) = None;
            }
            self.q.Shutdown()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Файл из памяти: пишем во временный.
    fn disk(name: &str, b: &[u8]) -> Arc<File> {
        let p = std::env::temp_dir().join(format!("blik-{}-{name}", std::process::id()));
        std::fs::write(&p, b).unwrap();
        // Файл исчезнет сам, когда его закроют.
        Arc::new(std::fs::OpenOptions::new().read(true).access_mode(0x8001_0000).custom_flags(0x0400_0000).open(p).unwrap())
    }

    fn all(t: &mut Track) -> Vec<(u64, u32, bool, i64, i64)> {
        std::iter::from_fn(|| t.cursor.next().unwrap()).map(|p| (p.at, p.size, p.key, p.ts / 10_000, p.len / 10_000)).collect()
    }

    /// Запись MKV: номер, длина, содержимое.
    fn el(id: u32, b: &[u8]) -> Vec<u8> {
        let id = id.to_be_bytes();
        [&id[id.iter().position(|x| *x > 0).unwrap()..], &(0x1000_0000u32 | b.len() as u32).to_be_bytes(), b].concat()
    }

    #[test]
    fn reads_mkv() {
        let track = |no, kind, codec: &str| el(0xAE, &[el(0xD7, &[no]), el(0x83, &[kind]), el(0x86, codec.as_bytes()), el(0x23E383, &40_000_000u32.to_be_bytes())].concat());
        let block = |no: u8, at: u16, flags: u8, b: &[u8]| el(0xA3, &[&[0x80 | no], &at.to_be_bytes()[..], &[flags], b].concat());
        // Второй кусок без длины, в нём склеенный звук и кадр в группе без ссылок назад.
        let one = el(0x1F43B675, &[el(0xE7, &[0]), block(1, 0, 128, b"key"), block(2, 0, 0, b"snd"), block(1, 40, 0, b"next")].concat());
        let group = el(0xA0, &[el(0xA1, &[0x81, 0, 0, 0, b'K']), el(0x9B, &[80])].concat());
        let two = [&[0x1F, 0x43, 0xB6, 0x75, 0xFF][..], &el(0xE7, &[100]), &group, &block(2, 0, 2, &[2, 1, 2, b'a', b'b', b'b', b'c', b'c', b'c']), &block(1, 80, 0, b"end")].concat();
        let body = |mid: &[u8]| [el(0x1A45DFA3, &[]), vec![0x18, 0x53, 0x80, 0x67, 0xFF], el(0x1654AE6B, &[track(1, 1, "V_VP9"), track(2, 2, "A_OPUS")].concat()), one.clone(), mid.to_vec(), two.clone()].concat();
        let b = body(&[]);
        let mut v = crate::mkv::open(&disk("a", &b)).unwrap();
        let got = all(&mut v[0]);
        assert_eq!(got.iter().map(|p| (p.1, p.2, p.3, p.4)).collect::<Vec<_>>(), [(3, true, 0, 40), (4, false, 40, 40), (1, true, 100, 80), (3, false, 180, 40)]);
        assert_eq!(b[got[2].0 as usize], b'K');
        assert_eq!(all(&mut v[1]).iter().map(|p| (p.1, p.3)).collect::<Vec<_>>(), [(3, 0), (1, 100), (2, 140), (3, 180)]);
        // Без оглавления: с последнего ключевого кадра не позже места.
        for (t, ts) in [(170, 100), (100, 100), (99, 0), (0, 0)] {
            v[0].cursor.seek(t * 10_000).unwrap();
            assert_eq!(v[0].cursor.next().unwrap().unwrap().ts, ts * 10_000);
        }
        // Мусор между кусками пропускаем.
        let mut v = crate::mkv::open(&disk("b", &body(&[0; 99]))).unwrap();
        assert_eq!(all(&mut v[0]).len(), 4);
    }

    #[test]
    fn reads_mp4() {
        let bx = |k: &[u8; 4], b: &[u8]| [&(b.len() as u32 + 8).to_be_bytes()[..], k, b].concat();
        let words = |v: &[u32]| v.iter().flat_map(|x| x.to_be_bytes()).collect::<Vec<u8>>();
        let entry = [vec![0; 78], bx(b"vpcC", &[0; 8])].concat();
        let film = |edit: &[u32], pos: u32| {
            let stbl = [
                bx(b"stsd", &[words(&[0, 1]), bx(b"vp09", &entry)].concat()),
                bx(b"stts", &words(&[0, 1, 4, 40])),
                bx(b"ctts", &words(&[0, 2, 1, 80, 3, 40])),
                bx(b"stsc", &words(&[0, 2, 1, 3, 1, 2, 1, 1])),
                bx(b"stsz", &words(&[0, 0, 4, 5, 6, 7, 8])),
                bx(b"stco", &words(&[0, 2, pos, pos + 100])),
                bx(b"stss", &words(&[0, 2, 1, 3])),
            ]
            .concat();
            let mdia = [bx(b"mdhd", &words(&[0, 0, 0, 1000, 160])), bx(b"minf", &bx(b"stbl", &stbl))].concat();
            let trak = [bx(b"edts", &bx(b"elst", &words(edit))), bx(b"mdia", &mdia)].concat();
            [bx(b"moov", &[bx(b"mvhd", &words(&[0, 0, 0, 100, 16])), bx(b"trak", &trak)].concat()), bx(b"mdat", &[1; 900])].concat()
        };
        // Сдвиг на 80 мс и пустые 50 мс в начале.
        let mut v = crate::mp4::open(&disk("c", &film(&[0, 2, 5, u32::MAX, 65536, 16, 80, 65536], 600))).unwrap();
        let want = [(600, 5, true, 50, 40), (605, 6, false, 50, 40), (611, 7, true, 90, 40), (700, 8, false, 130, 40)];
        assert_eq!(all(&mut v[0]), want);
        for (t, at) in [(125, 611), (89, 600), (999, 611), (0, 600)] {
            v[0].cursor.seek(t * 10_000).unwrap();
            assert_eq!(v[0].cursor.next().unwrap().unwrap().at, at);
        }
        // Настоящий монтаж и трансляции оставляем Windows.
        assert!(crate::mp4::open(&disk("d", &film(&[0, 2, 5, 0, 65536, 16, 80, 65536], 600))).unwrap().is_empty());
    }

    /// Все кадры дорожки: время, длительность, ключевой ли, свёртка данных.
    type Sum = (i64, i64, bool, Vec<(usize, u64)>);

    const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;

    fn pull(r: &IMFSourceReader, i: u32, nal: bool) -> std::result::Result<Option<Sum>, String> {
        unsafe {
            loop {
                let (mut f, mut ts, mut got) = (0, 0, None);
                r.ReadSample(i, 0, None, Some(&mut f), Some(&mut ts), Some(&mut got)).map_err(|e| e.to_string())?;
                if f & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
                    return Err("error".into());
                }
                let Some(s) = got else {
                    if f & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                        return Ok(None);
                    }
                    continue;
                };
                let b = s.ConvertToContiguousBuffer().unwrap();
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n)).unwrap();
                let d = std::slice::from_raw_parts(p, n as usize);
                let hash = |d: &[u8]| (d.len(), d.iter().fold(1, |h: u64, b| (h ^ *b as u64).wrapping_mul(0x100000001b3)) >> 48);
                let sum = if nal { crate::bits::split(d).iter().map(|n| hash(n)).collect() } else { vec![hash(d)] };
                b.Unlock().unwrap();
                return Ok(Some((ts, s.GetSampleDuration().unwrap_or(0), s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0, sum)));
            }
        }
    }

    fn turn(r: &IMFSourceReader, i: u32, t: Option<i64>) -> bool {
        unsafe {
            r.SetStreamSelection(ALL, false).is_ok() && r.SetStreamSelection(i, true).is_ok() && t.is_none_or(|t| r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(t)).is_ok())
        }
    }

    /// Портит файлы и проверяет, что чтение не падает и не зацикливается. BLIK_FILES: небольшие файлы через «;».
    #[test]
    #[ignore]
    fn survives_damage() {
        let mut seed = 7u64;
        let mut rnd = move |n: usize| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n.max(1)
        };
        let dir = std::env::temp_dir().join(format!("blik-damage-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let to = dir.join("f");
        let (mut opened, mut packets) = (0, 0u64);
        for f in std::env::var("BLIK_FILES").unwrap().split(';') {
            let good = std::fs::read(f).unwrap();
            // Таблицы MP4 бывают и в конце.
            let moov = good.windows(4).position(|w| w == b"moov").unwrap_or(0);
            for round in 0..400 {
                let mut b = good.clone();
                match round % 4 {
                    0 => b.truncate(rnd(good.len())),
                    1 => (0..20).for_each(|_| b[rnd(good.len())] = rnd(256) as u8),
                    k => {
                        for _ in 0..k * 2 {
                            let i = (moov + rnd(3000)).min(b.len() - 5);
                            if rnd(2) == 0 { b[i] = [0, 255, 127, 128][rnd(4)] } else { b[i..i + 4].fill([0, 255][rnd(2)]) }
                        }
                    }
                }
                std::fs::write(&to, &b).unwrap();
                let f = Arc::new(File::open(&to).unwrap());
                let Some(v) = (if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) { crate::mkv::open(&f) } else { crate::mp4::open(&f) }) else { continue };
                opened += 1;
                for mut t in v {
                    for to in [None, Some(30_000_000), Some(1), Some(i64::MAX / 4), Some(15_000_000)] {
                        if to.is_some_and(|x| t.cursor.seek(x).is_err()) {
                            continue;
                        }
                        let mut n = 0;
                        while let Ok(Some(_)) = t.cursor.next() {
                            n += 1;
                            assert!(n < 20_000_000, "loop in round {round}");
                            if n > 3000 {
                                break;
                            }
                        }
                        packets += n;
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(dir);
        println!("opened {opened}, packets {packets}");
    }

    /// Сравнивает каждый кадр с чтением Windows. BLIK_FILES: файлы через «;».
    #[test]
    #[ignore]
    fn same_as_windows() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap();
        }
        let (mut own, mut win, mut bad) = (0, 0, 0);
        for f in std::env::var("BLIK_FILES").unwrap().split(';') {
            let name = f.rsplit('/').take(2).collect::<Vec<_>>().join(" < ");
            let p = Path::new(f);
            let Ok(a) = crate::own::theirs(p) else { continue };
            let Some(b) = crate::own::ours(p) else {
                win += 1;
                println!("WIN  {name}");
                continue;
            };
            own += 1;
            let mut note = vec![];
            if std::env::var("BLIK_ORDER").is_ok() {
                for (who, r) in [("win", &a), ("own", &b)] {
                    for i in 0..9 {
                        let Ok(t) = (unsafe { r.GetNativeMediaType(i, 0) }) else { break };
                        let lang = unsafe { r.GetPresentationAttribute(i, &MF_SD_LANGUAGE) };
                        println!("   {who} {i} {:x} ch {:?} {lang:?}", unsafe { t.GetGUID(&MF_MT_SUBTYPE).unwrap().data1 }, unsafe { t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS) }.ok());
                    }
                }
            }
            for i in 0..64 {
                let Ok(t) = (unsafe { a.GetNativeMediaType(i, 0) }) else { break };
                let kind = unsafe { t.GetGUID(&MF_MT_SUBTYPE).unwrap() };
                let nal = kind == MFVideoFormat_H264 || kind == MFVideoFormat_HEVC;
                let video = is_video(&kind);
                let to = (i > 0).then_some(0);
                (turn(&a, i, to), turn(&b, i, to));
                // Windows не учитывает сдвиг дорожки MP4: он должен быть у всех кадров один.
                let mut moved = None;
                let (mut n, mut span, mut list) = (0, 0, vec![]);
                loop {
                    if list.len() == 2500 {
                        break;
                    }
                    let (x, y) = (pull(&a, i, nal), pull(&b, i, nal));
                    if let (Ok(Some(x)), Ok(Some(y))) = (&x, &y) {
                        // Длительность Windows округляет по-своему до единицы времени дорожки.
                        span += ((x.1 - y.1).abs() > 10001) as i32;
                        list.push(y.0);
                        // Лишние настройки перед ключевым кадром не мешают.
                        let same = x.3 == y.3 || nal && y.2 && x.3.last() == y.3.last() && y.3.iter().all(|n| x.3.contains(n));
                        if (x.0 - y.0 - *moved.get_or_insert(x.0 - y.0)).abs() <= 1 && x.2 == y.2 && same {
                            n += 1;
                            continue;
                        }
                    }
                    if x != y {
                        note.push(format!("s{i} kind {:x} #{n}: {x:?} / {y:?}", kind.data1));
                    }
                    break;
                }
                let moved = moved.unwrap_or(0);
                if moved != 0 {
                    print!("[s{i} {} ms] ", moved / 10000);
                }
                if moved != 0 && name.contains(".mkv") || moved.abs() > 2_000_000 {
                    note.push(format!("s{i} moved {moved}"));
                }
                if span > 0 {
                    note.push(format!("s{i} other len {span} of {n}"));
                }
                // Перемотки: ключевой кадр не позже места и не раньше, чем у Windows; звук начинается раньше места.
                let end = *list.iter().max().unwrap_or(&0);
                let zero = *list.first().unwrap_or(&0);
                for k in [35, 80, 5, 99, 50, 0] {
                    let t = end * k / 100;
                    let ok = turn(&a, i, Some(t));
                    if !turn(&b, i, Some(t)) {
                        continue;
                    }
                    let (x, y) = (if ok { pull(&a, i, nal) } else { Err("no".into()) }, pull(&b, i, nal));
                    if std::env::var("BLIK_ORDER").is_ok() {
                        println!("   s{i} seek {t}: {x:?} / {y:?}");
                    }
                    let good = match (&x, &y) {
                        (_, Ok(Some(y))) if video => y.2 && (y.0 <= t || y.0 == zero) && !matches!(&x, Ok(Some(x)) if x.0 - moved > y.0 && x.0 <= t),
                        (_, Ok(Some(y))) => y.0 <= t || y.0 == zero,
                        _ => x.is_err(),
                    };
                    if !good {
                        note.push(format!("s{i} seek {t}: {x:?} / {y:?}"));
                    }
                }
            }
            bad += !note.is_empty() as i32;
            println!("{} {name}{}", if note.is_empty() { "same" } else { "DIFF" }, note.iter().map(|n| format!("\n     {n}")).collect::<String>());
        }
        println!("own {own}, windows {win}, different {bad}");
    }
}
