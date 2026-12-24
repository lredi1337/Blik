//! Декодирование H.264 и HEVC видеокартой напрямую, без декодера Windows: тот держит
//! запас из 10-11 кадров, а здесь их ровно столько, сколько нужно самому видео.
//! Всё непривычное (чересстрочность, 4:2:2, повреждённые заголовки) отдаём декодеру Windows.

use crate::bits::{self, Look};
use crate::h264::H264;
use crate::hevc::Hevc;
use crate::own::VIDEO;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::*;

/// Место кадра в памяти видеокарты; свободно, когда о нём никто не помнит.
#[derive(Clone, Default)]
pub struct Slot(Rc<u32>);

impl Slot {
    pub fn layer(&self) -> u32 {
        *self.0
    }
}

/// Дописывает числа так, как они лежат в памяти.
pub fn raw<T: Copy>(w: &mut Vec<u8>, v: &[T]) {
    w.extend(unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, size_of_val(v)) });
}

/// Что сделать с очередным куском файла.
#[derive(Default)]
pub struct Plan {
    /// Какие части куска это сам кадр; пусто: показывать нечего.
    pub parts: Vec<usize>,
    /// Описание кадра для драйвера и места в нём, куда вписать слой и номер.
    pub params: Vec<u8>,
    pub current: usize,
    pub number: usize,
    pub matrix: Vec<u8>,
    /// Опорные кадры: пока кадр не отправлен, их места заняты.
    pub uses: Vec<Slot>,
    /// Порядок показа.
    pub poc: i32,
    pub show: bool,
    /// Кадр станет опорным.
    pub stays: bool,
    /// Всё прежнее показать раньше этого кадра.
    pub fresh: bool,
    pub reset: bool,
    pub delay: usize,
    pub keep: usize,
    pub size: (u32, u32),
    pub part: (i32, i32, u32, u32),
    pub look: Look,
    pub ten: bool,
    pub light: Option<u32>,
}

/// Разбор одного из форматов сжатия.
pub trait Codec {
    fn head(&mut self, nals: &[&[u8]]) -> Option<()>;
    /// После перемотки опорных кадров нет.
    fn flush(&mut self);
    /// None: видео непривычное.
    fn plan(&mut self, nals: &[&[u8]], clean: bool) -> Option<Plan>;
    /// Где лежит последний опорный кадр.
    fn placed(&mut self, slot: &Slot);
}

/// Готовый кадр.
#[derive(Clone)]
pub struct Pic {
    pub tex: ID3D11Texture2D,
    pub slot: Slot,
    pub ts: i64,
    pub len: i64,
}

/// Вид кадров: пока он тот же, декодер не пересоздаём.
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Form {
    pub size: (u32, u32),
    pub part: (i32, i32, u32, u32),
    pub ten: bool,
    pub look: Look,
    pub light: Option<u32>,
    keep: usize,
}

struct Card {
    dec: ID3D11VideoDecoder,
    tex: ID3D11Texture2D,
    views: Vec<ID3D11VideoDecoderOutputView>,
    slots: Vec<Slot>,
}

struct Wait {
    poc: i32,
    pic: Pic,
}

/// Кадр, готовый к отправке видеокарте.
struct Job {
    plan: Plan,
    /// Срезы подряд, каждый со своей меткой начала, и их места: начало и длина.
    body: Vec<u8>,
    cuts: Vec<(u32, u32)>,
    form: Form,
    ts: i64,
    len: i64,
}

pub struct Hard {
    vd: ID3D11VideoDevice,
    vc: ID3D11VideoContext,
    dev: ID3D11Device,
    codec: Box<dyn Codec>,
    hevc: bool,
    card: Option<Card>,
    pub form: Form,
    /// Декодированы, но ещё не подошла очередь, и готовые к показу.
    wait: Vec<Wait>,
    ready: VecDeque<(Pic, Form)>,
    /// Не поместился: ждёт, пока покажут кадр и освободится место.
    held: Option<Job>,
    count: u32,
    /// Файл прочитан; последний кадр отдан на показ.
    over: bool,
    end: bool,
}

fn odd<T>() -> Result<T> {
    Err(MF_E_INVALIDMEDIATYPE.into())
}


impl Hard {
    /// H.264 или HEVC.
    pub fn knows(r: &IMFSourceReader) -> bool {
        let kind = unsafe { r.GetNativeMediaType(VIDEO, 0).and_then(|t| t.GetGUID(&MF_MT_SUBTYPE)) };
        kind.is_ok_and(|k| k == MFVideoFormat_H264 || k == MFVideoFormat_HEVC)
    }

    /// None: пусть декодирует Windows.
    pub fn open(r: &IMFSourceReader, dev: &ID3D11Device) -> Option<Hard> {
        if Hard::knows(r) { Hard::start(r, dev).ok() } else { None }
    }

    /// Настраивает чтение сжатых кадров.
    fn start(r: &IMFSourceReader, dev: &ID3D11Device) -> Result<Hard> {
        unsafe {
            r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            r.SetStreamSelection(VIDEO, true)?;
            let t = r.GetNativeMediaType(VIDEO, 0)?;
            let hevc = t.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_HEVC;
            r.SetCurrentMediaType(VIDEO, None, &t)?;
            let mut codec: Box<dyn Codec> = if hevc { Box::new(Hevc::default()) } else { Box::new(H264::default()) };
            codec.flush();
            // Заголовки бывают и в самом потоке: здесь их может не быть.
            if let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) {
                let mut b = vec![0u8; n as usize];
                t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut b, None)?;
                if codec.head(&bits::split(&b)).is_none() {
                    return odd();
                }
            }
            let mut h = Hard { vd: dev.cast()?, vc: dev.GetImmediateContext()?.cast()?, dev: dev.clone(), codec, hevc, card: None, form: Form::default(), wait: vec![], ready: VecDeque::new(), held: None, count: 0, over: false, end: false };
            // Первый кадр сразу показывает, справимся ли, и сообщает вид картинки.
            while h.ready.is_empty() && h.wait.is_empty() && !h.end {
                h.feed(r)?;
            }
            if h.card.is_none() { odd() } else { Ok(h) }
        }
    }

    /// Чтение перешло на другое место файла.
    pub fn flush(&mut self) {
        self.codec.flush();
        self.wait.clear();
        self.ready.clear();
        (self.held, self.over, self.end) = (None, false, false);
    }

    /// Следующий кадр по порядку показа; None: файл кончился. form меняется вместе с кадром.
    pub fn next(&mut self, r: &IMFSourceReader) -> Result<Option<Pic>> {
        loop {
            if let Some((p, f)) = self.ready.pop_front() {
                self.form = f;
                return Ok(Some(p));
            }
            if self.end {
                return Ok(None);
            }
            self.feed(r)?;
        }
    }

    /// Отдаёт на показ кадры, у которых уже не может быть более ранних: ждут не больше left.
    fn release(&mut self, left: usize, form: Form) {
        while self.wait.len() > left {
            let i = (0..self.wait.len()).min_by_key(|i| self.wait[*i].poc).unwrap();
            self.ready.push_back((self.wait.swap_remove(i).pic, form));
        }
    }

    /// Читает и декодирует один кусок файла.
    fn feed(&mut self, r: &IMFSourceReader) -> Result<()> {
        if let Some(j) = self.held.take() {
            self.run(j)?;
            self.finish();
            return Ok(());
        }
        unsafe {
            let (mut f, mut ts, mut got) = (0, 0, None);
            r.ReadSample(VIDEO, 0, None, Some(&mut f), Some(&mut ts), Some(&mut got))?;
            if f & (MF_SOURCE_READERF_ERROR.0 | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0 | MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0) as u32 != 0 {
                return odd();
            }
            if let Some(s) = got {
                let clean = s.GetUINT32(&MFSampleExtension_CleanPoint).is_ok_and(|v| v != 0);
                let len = s.GetSampleDuration().unwrap_or(0);
                let b = s.ConvertToContiguousBuffer()?;
                let (mut p, mut n) = (std::ptr::null_mut(), 0);
                b.Lock(&mut p, None, Some(&mut n))?;
                let r = self.take(std::slice::from_raw_parts(p, n as usize), clean, ts, len);
                b.Unlock()?;
                r?;
            }
            // Последний кадр ещё может ждать места: файл кончится вместе с ним.
            self.over |= f & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            self.finish();
            Ok(())
        }
    }

    fn finish(&mut self) {
        if self.over && self.held.is_none() && !self.end {
            self.end = true;
            self.release(0, self.last());
        }
    }

    /// Вид самых новых кадров.
    fn last(&self) -> Form {
        self.ready.back().map_or(self.form, |r| r.1)
    }

    fn take(&mut self, d: &[u8], clean: bool, ts: i64, len: i64) -> Result<()> {
        let nals = bits::split(d);
        let Some(p) = self.codec.plan(&nals, clean) else { return odd() };
        if p.parts.is_empty() {
            return Ok(());
        }
        let form = Form { size: p.size, part: p.part, ten: p.ten, look: p.look, light: p.light, keep: p.keep };
        let (mut body, mut cuts) = (Vec::with_capacity(d.len() + 128), vec![]);
        for i in &p.parts {
            cuts.push((body.len() as u32, nals[*i].len() as u32 + 3));
            body.extend([0, 0, 1]);
            body.extend(nals[*i]);
        }
        // В конце нули до ровного числа: они входят в последний срез.
        let more = body.len().next_multiple_of(128) - body.len();
        body.resize(body.len() + more, 0);
        cuts.last_mut().unwrap().1 += more as u32;
        self.run(Job { plan: p, body, cuts, form, ts, len })
    }

    fn run(&mut self, mut j: Job) -> Result<()> {
        if std::mem::take(&mut j.plan.fresh) || std::mem::take(&mut j.plan.reset) {
            self.release(0, self.last());
        }
        let (form, old) = (j.form, self.last());
        if self.card.is_none() || (old.size, old.ten) != (form.size, form.ten) || old.keep < form.keep {
            self.card = Some(self.card(&form)?);
        }
        if self.ready.is_empty() {
            self.form = form;
        }
        let card = self.card.as_ref().unwrap();
        // Ссылку держит только список: кадр не опорный, не ждёт показа и не на экране.
        let Some(slot) = card.slots.iter().find(|s| Rc::strong_count(&s.0) == 1).cloned() else {
            if self.ready.is_empty() && self.wait.is_empty() {
                return odd();
            }
            if self.ready.is_empty() {
                self.release(self.wait.len() - 1, old);
            }
            self.held = Some(j);
            return Ok(());
        };
        self.draw(card, &j, &slot)?;
        self.count += 1;
        let p = &j.plan;
        if p.stays {
            self.codec.placed(&slot);
        }
        if p.show {
            let pic = Pic { tex: card.tex.clone(), slot, ts: j.ts, len: j.len };
            self.wait.push(Wait { poc: p.poc, pic });
            self.release(p.delay, form);
        }
        Ok(())
    }

    /// Создаёт декодер и память для кадров.
    fn card(&self, f: &Form) -> Result<Card> {
        unsafe {
            let guid = match (self.hevc, f.ten) {
                (false, _) => D3D11_DECODER_PROFILE_H264_VLD_NOFGT,
                (_, false) => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
                _ => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN10,
            };
            let format = if f.ten { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 };
            if !self.vd.CheckVideoDecoderFormat(&guid, format)?.as_bool() {
                return odd();
            }
            let d = D3D11_VIDEO_DECODER_DESC { Guid: guid, SampleWidth: f.size.0, SampleHeight: f.size.1, OutputFormat: format };
            // Заголовки срезов драйвер разбирает сам: у H.264 это вид 2, у HEVC вид 1.
            let want = if self.hevc { 1 } else { 2 };
            let mut conf = None;
            for i in 0..self.vd.GetVideoDecoderConfigCount(&d)? {
                let mut c = D3D11_VIDEO_DECODER_CONFIG::default();
                self.vd.GetVideoDecoderConfig(&d, i, &mut c)?;
                if c.ConfigBitstreamRaw == want {
                    conf = Some(c);
                    break;
                }
            }
            let Some(conf) = conf else { return odd() };
            // Ещё одно место кадру на экране, а у H.264 и декодируемому: HEVC его уже посчитал.
            let n = f.keep + 2 - self.hevc as usize;
            let edge = if self.hevc { 128 } else { 16 };
            let t = D3D11_TEXTURE2D_DESC {
                Width: f.size.0.next_multiple_of(edge),
                Height: f.size.1.next_multiple_of(edge),
                MipLevels: 1,
                ArraySize: n as u32,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_DECODER.0 as u32,
                ..Default::default()
            };
            let mut tex = None;
            self.dev.CreateTexture2D(&t, None, Some(&mut tex))?;
            let tex = tex.ok_or(Error::from(E_FAIL))?;
            let mut views = vec![];
            for i in 0..n {
                let mut d = D3D11_VIDEO_DECODER_OUTPUT_VIEW_DESC { DecodeProfile: guid, ViewDimension: D3D11_VDOV_DIMENSION_TEXTURE2D, ..Default::default() };
                d.Anonymous.Texture2D.ArraySlice = i as u32;
                let mut v = None;
                self.vd.CreateVideoDecoderOutputView(&tex, &d, Some(&mut v))?;
                views.push(v.ok_or(Error::from(E_FAIL))?);
            }
            Ok(Card { dec: self.vd.CreateVideoDecoder(&d, &conf)?, tex, views, slots: (0..n as u32).map(|i| Slot(Rc::new(i))).collect() })
        }
    }

    /// Отправляет кадр видеокарте.
    fn draw(&self, c: &Card, j: &Job, slot: &Slot) -> Result<()> {
        unsafe {
            let mut tries = 0;
            while let Err(e) = self.vc.DecoderBeginFrame(&c.dec, &c.views[slot.layer() as usize], 0, None) {
                // Видеокарта занята прежними кадрами.
                let busy = [0x8000000Au32, 0x8876021C].contains(&(e.code().0 as u32));
                tries += 1;
                if !busy || tries > 500 {
                    return Err(e);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            let r = self.fill(c, j, slot);
            let end = self.vc.DecoderEndFrame(&c.dec);
            r.and(end)
        }
    }

    unsafe fn put(&self, c: &Card, kind: D3D11_VIDEO_DECODER_BUFFER_TYPE, size: usize, f: impl FnOnce(&mut [u8])) -> Result<D3D11_VIDEO_DECODER_BUFFER_DESC> {
        unsafe {
            let (mut n, mut p) = (0, std::ptr::null_mut());
            self.vc.GetDecoderBuffer(&c.dec, kind, &mut n, &mut p)?;
            let fits = size <= n as usize;
            if fits {
                f(std::slice::from_raw_parts_mut(p as *mut u8, size));
            }
            self.vc.ReleaseDecoderBuffer(&c.dec, kind)?;
            if fits { Ok(D3D11_VIDEO_DECODER_BUFFER_DESC { BufferType: kind, DataSize: size as u32, ..Default::default() }) } else { odd() }
        }
    }

    fn fill(&self, c: &Card, j: &Job, slot: &Slot) -> Result<()> {
        let p = &j.plan;
        unsafe {
            let mut params = p.params.clone();
            params[p.current] = slot.layer() as u8;
            params[p.number..p.number + 4].copy_from_slice(&(self.count + 1).to_le_bytes());
            let mut v = vec![self.put(c, D3D11_VIDEO_DECODER_BUFFER_PICTURE_PARAMETERS, params.len(), |b| b.copy_from_slice(&params))?];
            if !p.matrix.is_empty() {
                v.push(self.put(c, D3D11_VIDEO_DECODER_BUFFER_INVERSE_QUANTIZATION_MATRIX, p.matrix.len(), |b| b.copy_from_slice(&p.matrix))?);
            }
            v.push(self.put(c, D3D11_VIDEO_DECODER_BUFFER_BITSTREAM, j.body.len(), |b| b.copy_from_slice(&j.body))?);
            let mut heads: Vec<u8> = vec![];
            for (at, n) in &j.cuts {
                raw(&mut heads, &[*at, *n]);
                raw(&mut heads, &[0u16]);
            }
            v.push(self.put(c, D3D11_VIDEO_DECODER_BUFFER_SLICE_CONTROL, heads.len(), |b| b.copy_from_slice(&heads))?);
            self.vc.SubmitDecoderBuffers(&c.dec, &v)
        }
    }
}
