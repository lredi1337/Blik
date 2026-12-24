//! Direct3D 11 + Direct2D + DirectComposition.
//! Дерево: чёрный фон окна -> слой видео (swapchain Media Foundation) -> слой интерфейса и фото.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Memory::*;
use windows::Win32::System::SystemServices::HEAP_OPTIMIZE_RESOURCES_INFORMATION;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::ass::Doc;
use crate::assdraw::Painter;

/// Одно устройство на всё: интерфейс, фото и видео.
fn create_device() -> Result<ID3D11Device> {
    let mut last = Error::from(E_FAIL);
    let video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    for (ty, flags) in [(D3D_DRIVER_TYPE_HARDWARE, video), (D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_BGRA_SUPPORT), (D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)] {
        let mut dev = None;
        let r = unsafe {
            D3D11CreateDevice(None, ty, HMODULE::default(), flags, None, D3D11_SDK_VERSION, Some(&mut dev), None, None)
        };
        match r {
            Ok(()) => return Ok(dev.unwrap()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Возвращает системе опустевшие куски кучи: после запуска их оставляют драйвер и декодеры.
/// В отличие от EmptyWorkingSet, живые данные не выгружает.
pub fn compact() {
    let i = HEAP_OPTIMIZE_RESOURCES_INFORMATION { Version: 1, Flags: 0 };
    unsafe {
        let _ = HeapSetInformation(None, HeapOptimizeResources, Some(&i as *const _ as _), size_of_val(&i));
        if let Ok(h) = GetProcessHeap() {
            HeapCompact(h, HEAP_FLAGS(0));
        }
    }
}

pub const fn rgba(hex: u32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((hex >> 16) & 255) as f32 / 255.0,
        g: ((hex >> 8) & 255) as f32 / 255.0,
        b: (hex & 255) as f32 / 255.0,
        a,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct R {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
impl R {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> R {
        R { x, y, w, h }
    }
    pub fn has(&self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.x + self.w, bottom: self.y + self.h }
    }
}

#[derive(Clone, Copy)]
pub enum Font {
    Icon,
    SmallIcon,
    BigIcon,
    Text,
    Center,
    Title,
    MidIcon,
    Head,
    Small,
}

pub struct Gfx {
    pub d3d: ID3D11Device,
    lock: ID3D11Multithread,
    pub dc: ID2D1DeviceContext,
    swap: IDXGISwapChain1,
    dcomp: IDCompositionDevice,
    target: Option<IDCompositionTarget>,
    video: IDCompositionVisual,
    ui: IDCompositionVisual,
    ui_on: bool,
    /// Буферы скрытого слоя отданы системе.
    small: bool,
    dw: IDWriteFactory,
    brush: ID2D1SolidColorBrush,
    fonts: [IDWriteTextFormat; 9],
    pub w: u32,
    pub h: u32,
    pub dpi: f32,
}

/// Шрифты интерфейса: порядок как в Font.
fn make_fonts(dw: &IDWriteFactory) -> Result<[IDWriteTextFormat; 9]> {
    unsafe {
        let lang = crate::lang::locale();
        let mut coll = None;
        dw.GetSystemFontCollection(&mut coll, false)?;
        let coll = coll.unwrap();
        let pick = |names: &[PCWSTR]| -> PCWSTR {
            for n in names {
                let (mut i, mut ok) = (0, BOOL(0));
                if coll.FindFamilyName(*n, &mut i, &mut ok).is_ok() && ok.as_bool() {
                    return *n;
                }
            }
            names[names.len() - 1]
        };
        let icons = pick(&[w!("Segoe Fluent Icons"), w!("Segoe MDL2 Assets")]);
        let text = pick(&[w!("Segoe UI Variable Text"), w!("Segoe UI")]);
        let disp = pick(&[w!("Segoe UI Variable Display"), w!("Segoe UI")]);
        let mk = |fam: PCWSTR, size: f32, weight, center: bool| -> Result<IDWriteTextFormat> {
            let f = dw.CreateTextFormat(fam, None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, &lang)?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            if center {
                f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            }
            let sign = dw.CreateEllipsisTrimmingSign(&f)?;
            let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
            f.SetTrimming(&t, &sign)?;
            Ok(f)
        };
        Ok([
            mk(icons, 16.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            mk(icons, 10.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            mk(icons, 72.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            mk(text, 13.0, DWRITE_FONT_WEIGHT_NORMAL, false)?,
            mk(text, 13.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            mk(disp, 24.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true)?,
            mk(icons, 26.0, DWRITE_FONT_WEIGHT_NORMAL, true)?,
            mk(disp, 18.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, false)?,
            mk(text, 11.5, DWRITE_FONT_WEIGHT_NORMAL, false)?,
        ])
    }
}

impl Gfx {
    pub fn new(hwnd: HWND, w: u32, h: u32, dpi: f32) -> Result<Gfx> {
        unsafe {
            let d3d = create_device()?;
            // Видео декодируется в своих потоках на этом же устройстве.
            let lock: ID3D11Multithread = d3d.cast()?;
            let _ = lock.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice1 = d3d.cast()?;
            let _ = dxgi.SetMaximumFrameLatency(1);
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dev = factory.CreateDevice(&dxgi)?;
            let dc = dev.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);

            let f2: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Width: w.max(1),
                Height: h.max(1),
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_STRETCH,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
                ..Default::default()
            };
            let swap = f2.CreateSwapChainForComposition(&d3d, &desc, None)?;

            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let target = dcomp.CreateTargetForHwnd(hwnd, true)?;
            let root = dcomp.CreateVisual()?;
            let video = dcomp.CreateVisual()?;
            let ui = dcomp.CreateVisual()?;
            root.AddVisual(&video, false, None)?;
            root.AddVisual(&ui, true, &video)?;
            ui.SetContent(&swap)?;
            target.SetRoot(&root)?;
            dcomp.Commit()?;

            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = make_fonts(&dw)?;
            let brush = dc.CreateSolidColorBrush(&rgba(0xffffff, 1.0), None)?;
            let mut g = Gfx { d3d, lock, dc, swap, dcomp, target: Some(target), video, ui, ui_on: true, small: false, dw, brush, fonts, w: w.max(1), h: h.max(1), dpi };
            g.bind()?;
            Ok(g)
        }
    }

    fn bind(&mut self) -> Result<()> {
        unsafe {
            let surf: IDXGISurface = self.swap.GetBuffer(0)?;
            let props = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: self.dpi,
                dpiY: self.dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let bmp = self.dc.CreateBitmapFromDxgiSurface(&surf, Some(&props))?;
            self.dc.SetTarget(&bmp);
            self.dc.SetDpi(self.dpi, self.dpi);
        }
        Ok(())
    }

    pub fn resize(&mut self, w: u32, h: u32, dpi: f32) -> Result<()> {
        if w == 0 || h == 0 || (w == self.w && h == self.h && dpi == self.dpi) {
            return Ok(());
        }
        (self.w, self.h, self.dpi) = (w, h, dpi);
        // Скрытому слою буферы не нужны: размер подставится, когда он понадобится.
        if self.small { Ok(()) } else { self.buffers(w, h) }
    }

    fn buffers(&mut self, w: u32, h: u32) -> Result<()> {
        unsafe {
            self.dc.SetTarget(None);
            self.swap.ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        self.bind()
    }

    /// Перед рисованием возвращает скрытому слою буферы нужного размера.
    pub fn wake_ui(&mut self) -> Result<()> {
        if self.small {
            self.buffers(self.w, self.h)?;
            self.small = false;
        }
        Ok(())
    }
    /// Два буфера во весь экран это 16 МБ на Full HD: скрытому слою они не нужны.
    pub fn free_ui(&mut self) {
        if !self.ui_on && !self.small {
            self.small = true;
            let _ = self.buffers(8, 8);
            self.trim();
        }
    }

    /// Слой интерфейса убирается из дерева целиком: чистое видео может уйти в аппаратный overlay.
    /// true, если видимость поменялась.
    pub fn show_ui(&mut self, on: bool) -> bool {
        let new = on != self.ui_on;
        if new {
            self.ui_on = on;
            unsafe {
                let _ = if on { self.ui.SetContent(&self.swap) } else { self.ui.SetContent(None) };
                let _ = self.dcomp.Commit();
            }
        }
        new
    }

    /// Отдаёт системе кэши Direct2D и драйвера: при следующем рисовании они создадутся снова.
    pub fn trim(&self) {
        unsafe {
            if let Ok(d) = self.dc.GetDevice() {
                d.ClearResources(0);
            }
        }
        self.cool();
    }

    /// Отдаёт рабочие буферы драйвера, они живут только от рисования до рисования.
    pub fn cool(&self) {
        if let Ok(d) = self.d3d.cast::<IDXGIDevice3>() {
            unsafe { d.Trim() };
        }
    }

    /// У окна может быть только один target: освобождаем перед пересозданием.
    pub fn release_target(&mut self) {
        self.target = None;
        unsafe {
            let _ = self.dcomp.Commit();
        }
    }

    pub fn set_video(&self, handle: Option<HANDLE>) -> Result<()> {
        unsafe {
            match handle {
                Some(h) => {
                    let s = self.dcomp.CreateSurfaceFromHandle(h);
                    // Движок каждый раз выдаёт новую копию, закрывать её должны мы.
                    let _ = CloseHandle(h);
                    let s = s?;
                    self.video.SetContent(&s)?;
                }
                None => self.video.SetContent(None)?,
            }
            self.dcomp.Commit()
        }
    }

    /// m: куда попадают точки кадра, с поворотом и отражением.
    pub fn place_video(&self, m: &Matrix3x2) {
        unsafe {
            let _ = self.video.SetTransform2(m);
            let _ = self.dcomp.Commit();
        }
    }

    pub fn begin(&self) {
        unsafe {
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(None);
        }
    }

    pub fn end(&self) -> Result<()> {
        unsafe {
            // Команды рисования не должны перемешаться с видео.
            self.lock.Enter();
            let r = self.dc.EndDraw(None, None);
            self.lock.Leave();
            r?;
            self.swap.Present(1, DXGI_PRESENT(0)).ok()
        }
    }

    pub fn bitmap(&self, w: u32, h: u32, data: &[u8]) -> Result<ID2D1Bitmap1> {
        assert!(data.len() >= w as usize * h as usize * 4);
        let p = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        unsafe { self.dc.CreateBitmap(D2D_SIZE_U { width: w, height: h }, Some(data.as_ptr() as _), w * 4, &p) }
    }

    /// SVG рисуется один раз в растр, вписанный в квадрат `side`.
    pub fn svg(&self, src: &[u8], side: f32) -> Result<(ID2D1Bitmap1, u32, u32)> {
        unsafe {
            let dc5: ID2D1DeviceContext5 = self.dc.cast()?;
            let stream = SHCreateMemStream(Some(src)).ok_or(Error::from(E_OUTOFMEMORY))?;
            let (w, h) = svg_size(&String::from_utf8_lossy(src));
            let k = side / w.max(h);
            let (pw, ph) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
            let doc = dc5.CreateSvgDocument(&stream, D2D_SIZE_F { width: w, height: h })?;
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            };
            let bmp = self.dc.CreateBitmap(D2D_SIZE_U { width: pw as u32, height: ph as u32 }, None, 0, &p)?;
            let old = self.dc.GetTarget()?;
            self.dc.SetTarget(&bmp);
            self.dc.SetDpi(96.0, 96.0);
            self.dc.BeginDraw();
            self.dc.Clear(None);
            self.dc.SetTransform(&Matrix3x2 { m11: k, m12: 0.0, m21: 0.0, m22: k, m31: 0.0, m32: 0.0 });
            dc5.DrawSvgDocument(&doc);
            let r = self.dc.EndDraw(None, None);
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.SetTarget(&old);
            self.dc.SetDpi(self.dpi, self.dpi);
            r?;
            Ok((bmp, pw as u32, ph as u32))
        }
    }

    pub fn fill(&self, r: R, radius: f32, c: D2D1_COLOR_F) {
        unsafe {
            self.brush.SetColor(&c);
            if radius > 0.0 {
                self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &self.brush);
            } else {
                self.dc.FillRectangle(&r.d2d(), &self.brush);
            }
        }
    }

    /// Сменился язык: от него зависит вид иероглифов.
    pub fn relang(&mut self) {
        if let Ok(f) = make_fonts(&self.dw) {
            self.fonts = f;
        }
    }

    /// Ширина строки.
    pub fn width(&self, s: &str, f: Font) -> f32 {
        let u: Vec<u16> = s.encode_utf16().collect();
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if let Ok(l) = self.dw.CreateTextLayout(&u, &self.fonts[f as usize], 4000.0, 40.0) {
                let _ = l.GetMetrics(&mut m);
            }
        }
        m.widthIncludingTrailingWhitespace.ceil()
    }

    pub fn text(&self, s: &str, f: Font, r: R, c: D2D1_COLOR_F) {
        let u: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.brush.SetColor(&c);
            self.dc.DrawText(&u, &self.fonts[f as usize], &r.d2d(), &self.brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    pub fn painter(&self) -> Result<Painter> {
        Painter::new(&self.dw, &self.dc)
    }

    /// Рисует всё внутри `f` полупрозрачным как одно целое.
    pub fn faded(&self, alpha: f32, f: impl FnOnce()) {
        if alpha >= 1.0 {
            return f();
        }
        let all = D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 };
        let p = D2D1_LAYER_PARAMETERS1 { contentBounds: all, maskTransform: Matrix3x2::identity(), opacity: alpha, ..Default::default() };
        unsafe { self.dc.PushLayer(&p, None) };
        f();
        unsafe { self.dc.PopLayer() };
    }

    pub fn styled(&self, p: &Painter, doc: &Doc, lift: f32) {
        p.draw(doc, &self.dc, &self.brush, lift);
    }

    /// Субтитры: белый текст с чёрной обводкой, прижат к низу области.
    /// back: с тёмной подложкой; edge: толщина обводки, 1 обычная; top: сверху, а не снизу.
    pub fn subtitle(&self, s: &str, r: R, size: f32, back: bool, edge: f32, top: bool) {
        let u: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            let Ok(f) = self.dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, &crate::lang::locale()) else {
                return;
            };
            let _ = f.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = f.SetParagraphAlignment(if top { DWRITE_PARAGRAPH_ALIGNMENT_NEAR } else { DWRITE_PARAGRAPH_ALIGNMENT_FAR });
            let Ok(l) = self.dw.CreateTextLayout(&u, &f, r.w, r.h) else { return };
            let mut m = DWRITE_TEXT_METRICS::default();
            if back && l.GetMetrics(&mut m).is_ok() {
                let p = size * 0.3;
                self.fill(R::new(r.x + m.left - p, r.y + m.top - p * 0.3, m.width + p * 2.0, m.height + p * 0.6), p * 0.6, rgba(0, 0.65));
            }
            let d = (size / 14.0).max(1.5) * edge;
            let rt: &ID2D1RenderTarget = &self.dc;
            let draw = |x: f32, y: f32| rt.DrawTextLayout(Vector2 { x: r.x + x, y: r.y + y }, &l, &self.brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            self.brush.SetColor(&rgba(0, 0.9));
            for i in 0..if edge > 0.0 { 12 } else { 0 } {
                let (y, x) = (i as f32 * std::f32::consts::TAU / 12.0).sin_cos();
                draw(x * d, y * d);
            }
            self.brush.SetColor(&rgba(0xffffff, 1.0));
            draw(0.0, 0.0);
        }
    }

    pub fn shade(&self, r: R, top: f32, bottom: f32) {
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: rgba(0, top) },
                D2D1_GRADIENT_STOP { position: 1.0, color: rgba(0, bottom) },
            ];
            let rt: &ID2D1RenderTarget = &self.dc;
            let Ok(c) = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: Vector2 { x: 0.0, y: r.y },
                endPoint: Vector2 { x: 0.0, y: r.y + r.h },
            };
            if let Ok(b) = self.dc.CreateLinearGradientBrush(&p, None, &c) {
                self.dc.FillRectangle(&r.d2d(), &b);
            }
        }
    }

    pub fn image(&self, b: &ID2D1Bitmap1, r: R, opacity: f32, mode: D2D1_INTERPOLATION_MODE) {
        unsafe { self.dc.DrawBitmap(b, Some(&r.d2d()), opacity, mode, None, None) }
    }

    /// Картинка с поворотом и отражением.
    pub fn turned(&self, b: &ID2D1Bitmap1, r: R, m: &Matrix3x2, mode: D2D1_INTERPOLATION_MODE) {
        unsafe {
            self.dc.SetTransform(m);
            self.dc.DrawBitmap(b, Some(&r.d2d()), 1.0, mode, None, None);
            self.dc.SetTransform(&Matrix3x2::identity());
        }
    }

    pub fn rounded_image(&self, b: &ID2D1Bitmap1, r: R, radius: f32) {
        unsafe {
            let Ok(br) = self.dc.CreateBitmapBrush(b, None, None) else { return };
            let s = b.GetSize();
            let k = (r.w / s.width).max(r.h / s.height);
            br.SetTransform(&Matrix3x2 {
                m11: k,
                m12: 0.0,
                m21: 0.0,
                m22: k,
                m31: r.x + (r.w - s.width * k) / 2.0,
                m32: r.y + (r.h - s.height * k) / 2.0,
            });
            br.SetInterpolationMode1(D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC);
            self.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius }, &br);
        }
    }
}

fn svg_size(s: &str) -> (f32, f32) {
    let start = s.find("<svg").unwrap_or(0);
    let tag = &s[start..s[start..].find('>').map_or(s.len(), |e| start + e)];
    let attr = |name: &str| -> Option<&str> {
        for q in ['"', '\''] {
            for lead in [' ', '\n', '\t', '\r'] {
                let key = format!("{lead}{name}={q}");
                if let Some(i) = tag.find(&key) {
                    let v = &tag[i + key.len()..];
                    return v.find(q).map(|e| &v[..e]);
                }
            }
        }
        None
    };
    let num = |v: &str| v.trim_end_matches("px").trim().parse::<f32>().ok().filter(|v| *v > 0.0);
    if let (Some(w), Some(h)) = (attr("width").and_then(num), attr("height").and_then(num)) {
        return (w, h);
    }
    if let Some(vb) = attr("viewBox") {
        let v: Vec<f32> = vb.split([' ', ',']).filter_map(|x| x.parse().ok()).collect();
        if v.len() == 4 && v[2] > 0.0 && v[3] > 0.0 {
            return (v[2], v[3]);
        }
    }
    (512.0, 512.0)
}

#[cfg(test)]
mod tests {
    use super::svg_size;
    #[test]
    fn svg_sizes() {
        assert_eq!(svg_size("<svg width=\"20px\" height='10'>"), (20.0, 10.0));
        assert_eq!(svg_size("<?xml?><svg viewBox=\"0 0 24 12\">"), (24.0, 12.0));
        assert_eq!(svg_size("<svg stroke-width=\"3\" width=\"100%\" height=\"100%\" viewBox='0,0,7,9'>"), (7.0, 9.0));
        assert_eq!(svg_size("junk"), (512.0, 512.0));
    }
}
