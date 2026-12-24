//! Контактный лист: кадры со всего видео на одной картинке. Рисуется в рабочем потоке, без окна.

use crate::ff::{self, Job};
use crate::files;
use std::path::Path;
use windows::Win32::Foundation::{E_FAIL, GENERIC_WRITE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::core::*;

const COLS: u32 = 4;
const ROWS: u32 = 5;
/// Длинная сторона кадра, промежуток и место под заголовок.
const SIDE: f32 = 480.0;
const GAP: u32 = 12;
const HEAD: u32 = 92;

/// size: размер видео для зрителя, note: строка под именем. Возвращает, удалось ли.
pub fn save(video: &Path, out: &Path, duration: f64, size: (u32, u32), hdr: bool, note: &str) -> bool {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let ok = draw(video, out, duration, size, hdr, note).is_ok();
        if !ok {
            let _ = std::fs::remove_file(out);
        }
        CoUninitialize();
        ok
    }
}

unsafe fn draw(video: &Path, out: &Path, duration: f64, size: (u32, u32), hdr: bool, note: &str) -> Result<()> {
    unsafe {
        let k = SIDE / size.0.max(size.1).max(1) as f32;
        let (tw, th) = ((size.0 as f32 * k).round().max(2.0) as u32, (size.1 as f32 * k).round().max(2.0) as u32);
        let (w, h) = (COLS * (tw + GAP) + GAP, HEAD + ROWS * (th + GAP));
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let page = wic.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let pf = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };
        let rt = d2d.CreateWicBitmapRenderTarget(&page, &D2D1_RENDER_TARGET_PROPERTIES { pixelFormat: pf, dpiX: 96.0, dpiY: 96.0, ..Default::default() })?;
        rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let font = |size: f32, bold: bool| -> Result<IDWriteTextFormat> {
            let f = dw.CreateTextFormat(w!("Segoe UI"), None, if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL }, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!(""))?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(f)
        };
        let (title, small) = (font(28.0, true)?, font(20.0, false)?);
        let ink = |v: f32, a: f32| rt.CreateSolidColorBrush(&D2D1_COLOR_F { r: v, g: v, b: v, a }, None);
        let (white, gray, shade) = (ink(1.0, 1.0)?, ink(0.65, 1.0)?, ink(0.0, 0.6)?);
        let text = |s: &str, f: &IDWriteTextFormat, x: f32, y: f32, w: f32, b: &ID2D1SolidColorBrush| {
            let s: Vec<u16> = s.encode_utf16().collect();
            rt.DrawText(&s, f, &D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + 40.0 }, b, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        };
        rt.BeginDraw();
        rt.Clear(Some(&D2D1_COLOR_F { r: 0.075, g: 0.075, b: 0.083, a: 1.0 }));
        let room = (w - GAP * 4) as f32;
        text(&video.file_name().unwrap_or_default().to_string_lossy(), &title, GAP as f32 * 2.0, 10.0, room, &white);
        text(note, &small, GAP as f32 * 2.0, 50.0, room, &gray);
        let mut got = 0;
        for i in 0..COLS * ROWS {
            let t = duration * (i as f64 + 0.5) / (COLS * ROWS) as f64;
            let (x, y) = ((GAP + i % COLS * (tw + GAP)) as f32, (HEAD + i / COLS * (th + GAP)) as f32);
            let r = D2D_RECT_F { left: x, top: y, right: x + tw as f32, bottom: y + th as f32 };
            if let Some(px) = ff::preview(video, t, (tw, th), true, hdr, &Job::default()) {
                let p = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { alphaMode: D2D1_ALPHA_MODE_IGNORE, ..pf }, dpiX: 96.0, dpiY: 96.0 };
                let b = rt.CreateBitmap(D2D_SIZE_U { width: tw, height: th }, Some(px.as_ptr() as _), tw * 4, &p)?;
                rt.DrawBitmap(&b, Some(&r), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
                got += 1;
            } else {
                rt.FillRectangle(&r, &shade);
            }
            // Подложка по длине надписи: время читается на любом кадре.
            let s = files::time(t);
            let wide: Vec<u16> = s.encode_utf16().collect();
            let mut m = DWRITE_TEXT_METRICS::default();
            dw.CreateTextLayout(&wide, &small, 200.0, 40.0)?.GetMetrics(&mut m)?;
            rt.FillRectangle(&D2D_RECT_F { left: x, top: r.bottom - 30.0, right: x + m.width + 14.0, bottom: r.bottom }, &shade);
            text(&s, &small, x + 7.0, r.bottom - 29.0, 200.0, &white);
        }
        rt.EndDraw(None, None)?;
        if got == 0 {
            return Err(E_FAIL.into());
        }
        let file = wic.CreateStream()?;
        file.InitializeFromFilename(&HSTRING::from(out), GENERIC_WRITE.0)?;
        let e = wic.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
        e.Initialize(&file, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        e.CreateNewFrame(&mut frame, std::ptr::null_mut())?;
        let frame = frame.ok_or(Error::from(E_FAIL))?;
        frame.Initialize(None)?;
        frame.SetSize(w, h)?;
        let mut kind = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut kind)?;
        frame.WriteSource(&page, std::ptr::null())?;
        frame.Commit()?;
        e.Commit()
    }
}
