//! Декодирование фото через WIC (кодеки Windows), в рабочем потоке.

use std::path::Path;
use windows::Win32::Foundation::{E_FAIL, E_OUTOFMEMORY, GENERIC_READ};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantToUInt32WithDefault};
use windows::Win32::System::Com::*;
use windows::core::*;

/// Предел стороны текстуры D3D11.
pub const MAX_SIDE: u32 = 16384;
pub const FULL: (u32, u32) = (MAX_SIDE, MAX_SIDE);

pub struct Img {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
    /// Полный размер кадра в файле, до поворота по EXIF.
    pub ow: u32,
    pub oh: u32,
    pub orient: u8,
    pub animated: bool,
}

impl Img {
    pub fn is_full(&self) -> bool {
        self.w == self.ow || self.w.max(self.h) >= MAX_SIDE
    }
}

fn factory() -> Result<IWICImagingFactory> {
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

fn meta(q: &IWICMetadataQueryReader, name: PCWSTR) -> Option<u32> {
    unsafe {
        let mut v = PROPVARIANT::default();
        q.GetMetadataByName(name, &mut v).ok()?;
        Some(PropVariantToUInt32WithDefault(&v, 0))
    }
}

pub fn load(path: &Path, fit: (u32, u32)) -> Result<Img> {
    unsafe {
        let f = factory()?;
        let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
        decode(&f, &d, fit)
    }
}

pub fn load_mem(buf: &[u8], fit: (u32, u32)) -> Result<Img> {
    unsafe {
        let f = factory()?;
        let s = f.CreateStream()?;
        s.InitializeFromMemory(buf)?;
        let d = f.CreateDecoderFromStream(&s, std::ptr::null(), WICDecodeMetadataCacheOnDemand)?;
        decode(&f, &d, fit)
    }
}

unsafe fn decode(f: &IWICImagingFactory, d: &IWICBitmapDecoder, fit: (u32, u32)) -> Result<Img> {
    unsafe {
        let count = d.GetFrameCount()?;
        let fmt = d.GetContainerFormat()?;
        let animated = fmt == GUID_ContainerFormatGif && count > 1;
        let mut frame = d.GetFrame(0)?;
        let (mut ow, mut oh) = (0, 0);
        frame.GetSize(&mut ow, &mut oh)?;
        if fmt == GUID_ContainerFormatIco {
            for i in 1..count {
                let fr = d.GetFrame(i)?;
                let (mut w, mut h) = (0, 0);
                fr.GetSize(&mut w, &mut h)?;
                if w > ow {
                    (frame, ow, oh) = (fr, w, h);
                }
            }
        }
        if ow == 0 || oh == 0 {
            return Err(E_FAIL.into());
        }

        // HEIF-декодер Windows поворачивает сам, остальным нужен EXIF.
        let mut orient = 1;
        if fmt != GUID_ContainerFormatHeif
            && let Ok(q) = frame.GetMetadataQueryReader()
        {
            let v = meta(&q, w!("/app1/ifd/{ushort=274}"))
                .or_else(|| meta(&q, w!("/ifd/{ushort=274}")))
                .or_else(|| meta(&q, w!("System.Photo.Orientation")));
            orient = v.filter(|v| (1..=8).contains(v)).unwrap_or(1) as u8;
        }

        let mut src: IWICBitmapSource = frame.cast()?;
        // Вписываем в экран так, как фото будет показано; EXIF 5..8 меняет стороны местами.
        let (fw, fh) = if orient >= 5 { (fit.1, fit.0) } else { fit };
        let k = (fw.min(MAX_SIDE) as f64 / ow as f64).min(fh.min(MAX_SIDE) as f64 / oh as f64);
        let (mut w, mut h) = (ow, oh);
        if k < 1.0 {
            w = ((ow as f64 * k).round() as u32).max(1);
            h = ((oh as f64 * k).round() as u32).max(1);
            let s = f.CreateBitmapScaler()?;
            s.Initialize(&src, w, h, WICBitmapInterpolationModeFant)?;
            src = s.cast()?;
        }
        if let Some(t) = to_srgb(f, &frame, &src) {
            src = t;
        }
        let c = f.CreateFormatConverter()?;
        c.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
        // Большому фото может не хватить памяти: это повод отказать, а не закрыться.
        let (mut data, n) = (Vec::new(), w as usize * h as usize * 4);
        data.try_reserve_exact(n).map_err(|_| Error::from(E_OUTOFMEMORY))?;
        data.resize(n, 0u8);
        c.CopyPixels(std::ptr::null(), w * 4, &mut data)?;
        Ok(Img { w, h, data, ow, oh, orient, animated })
    }
}

/// Перевод встроенного ICC-профиля (Display P3, Adobe RGB, CMYK) в sRGB. None, если не нужен.
unsafe fn to_srgb(f: &IWICImagingFactory, frame: &IWICBitmapFrameDecode, src: &IWICBitmapSource) -> Option<IWICBitmapSource> {
    unsafe {
        let ctx = f.CreateColorContext().ok()?;
        let mut n = 0;
        frame.GetColorContexts(&mut [Some(ctx.clone())], &mut n).ok()?;
        if n == 0 || ctx.GetType().ok()? != WICColorContextProfile {
            return None;
        }
        let mut len = 0;
        let _ = ctx.GetProfileBytes(&mut [], &mut len);
        let mut prof = vec![0u8; len as usize];
        ctx.GetProfileBytes(&mut prof, &mut len).ok()?;
        let find = |p: &[u8]| prof.windows(p.len()).any(|w| w == p);
        if find(b"sRGB") || find(b"s\0R\0G\0B") {
            return None;
        }
        let dst = f.CreateColorContext().ok()?;
        dst.InitializeFromExifColorSpace(1).ok()?;
        let t = f.CreateColorTransformer().ok()?;
        t.Initialize(src, &ctx, &dst, &GUID_WICPixelFormat32bppBGRA).ok()?;
        t.cast().ok()
    }
}

/// Больше точек в кадре анимации не берём: это уже 256 МБ памяти. Такой GIF покажем неподвижным.
const GIF_ROOM: u64 = 1 << 26;

/// Анимированный GIF: кадры декодируются по одному, в памяти живёт только холст.
pub struct Gif {
    f: IWICImagingFactory,
    d: IWICBitmapDecoder,
    count: u32,
    idx: u32,
    pub w: u32,
    pub h: u32,
    pub canvas: Vec<u8>,
    saved: Vec<u8>,
    dispose: (u32, [u32; 4]),
}

impl Gif {
    pub fn open(path: &Path) -> Result<Gif> {
        unsafe {
            let f = factory()?;
            let d = f.CreateDecoderFromFilename(&HSTRING::from(path), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand)?;
            let q = d.GetMetadataQueryReader()?;
            let w = meta(&q, w!("/logscrdesc/Width")).unwrap_or(0);
            let h = meta(&q, w!("/logscrdesc/Height")).unwrap_or(0);
            if w == 0 || h == 0 || w as u64 * h as u64 > GIF_ROOM {
                return Err(E_FAIL.into());
            }
            let count = d.GetFrameCount()?;
            Ok(Gif { f, d, count, idx: 0, w, h, canvas: vec![0; (w * h * 4) as usize], saved: Vec::new(), dispose: (0, [0; 4]) })
        }
    }

    /// Рисует следующий кадр на холст и возвращает его длительность в мс.
    pub fn step(&mut self) -> Result<u32> {
        unsafe {
            let stride = self.w as usize * 4;
            if self.idx == 0 {
                self.canvas.fill(0);
            } else if self.dispose.0 == 2 {
                let [x, y, w, h] = self.dispose.1.map(|v| v as usize);
                for r in y..y + h {
                    self.canvas[r * stride + x * 4..][..w * 4].fill(0);
                }
            } else if self.dispose.0 == 3 && self.saved.len() == self.canvas.len() {
                self.canvas.copy_from_slice(&self.saved);
            }

            let fr = self.d.GetFrame(self.idx)?;
            let (mut w, mut h) = (0, 0);
            fr.GetSize(&mut w, &mut h)?;
            if w as u64 * h as u64 > GIF_ROOM {
                return Err(E_FAIL.into());
            }
            let q = fr.GetMetadataQueryReader()?;
            let x = meta(&q, w!("/imgdesc/Left")).unwrap_or(0).min(self.w);
            let y = meta(&q, w!("/imgdesc/Top")).unwrap_or(0).min(self.h);
            let delay = meta(&q, w!("/grctlext/Delay")).unwrap_or(10) * 10;
            let dispose = meta(&q, w!("/grctlext/Disposal")).unwrap_or(0);
            if dispose == 3 {
                self.saved.clone_from(&self.canvas);
            }

            let c = self.f.CreateFormatConverter()?;
            c.Initialize(&fr, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)?;
            let mut px = vec![0u8; w as usize * h as usize * 4];
            c.CopyPixels(std::ptr::null(), w * 4, &mut px)?;
            let (cw, ch) = (w.min(self.w - x) as usize, h.min(self.h - y) as usize);
            for r in 0..ch {
                let s = &px[r * w as usize * 4..][..cw * 4];
                let t = &mut self.canvas[(y as usize + r) * stride + x as usize * 4..][..cw * 4];
                for (a, b) in t.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
                    if b[3] != 0 {
                        a.copy_from_slice(b);
                    }
                }
            }
            self.dispose = (dispose, [x, y, cw as u32, ch as u32]);
            self.idx = (self.idx + 1) % self.count;
            // Как в браузерах: слишком маленькая задержка означает 100 мс.
            Ok(if delay < 20 { 100 } else { delay })
        }
    }
}
