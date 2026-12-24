//! Кадры из ffmpeg на видеокарте. NV12 она сама переводит в цвета экрана: такой кадр
//! в 2,7 раза меньше обычного BGRA, поэтому через канал проходит и 4K. HDR идёт в P010.

use crate::gfx::Gfx;
use crate::look::{Tune, Shader, Tone, texture};
use std::cell::Cell;
use std::mem::ManuallyDrop;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::IDXGISurface;
use windows::core::*;

/// Перевод NV12 или P010 в RGB.
struct Turn {
    vc: ID3D11VideoContext1,
    vp: ID3D11VideoProcessor,
    from: ID3D11VideoProcessorInputView,
    to: ID3D11VideoProcessorOutputView,
}

pub struct Yuv {
    lock: ID3D11Multithread,
    dc: ID3D11DeviceContext,
    src: ID3D11Texture2D,
    turn: Option<Turn>,
    /// Картинка до настройки, шейдер и готовая картинка.
    fine: Option<(ID3D11ShaderResourceView, Shader, ID3D11RenderTargetView)>,
    pub look: Cell<Tune>,
    pub tone: Tone,
    pub bmp: ID2D1Bitmap1,
    /// Байт в строке и в кадре.
    row: u32,
    bytes: usize,
    size: (u32, u32),
}

impl Yuv {
    /// yuv: кадры NV12 (P010 у HDR), иначе BGRA; hd: цвета записаны по BT.709, иначе по BT.601.
    pub fn new(g: &Gfx, w: u32, h: u32, yuv: bool, hd: bool, tone: Tone, look: Tune) -> Result<Yuv> {
        unsafe {
            let dc = g.d3d.GetImmediateContext()?;
            let hdr = tone != Tone::Sdr;
            let both = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
            let dst = texture(&g.d3d, (w, h), DXGI_FORMAT_B8G8R8A8_UNORM, both)?;
            let src = texture(&g.d3d, (w, h), if !yuv { DXGI_FORMAT_B8G8R8A8_UNORM } else if hdr { DXGI_FORMAT_P010 } else { DXGI_FORMAT_NV12 }, if yuv { D3D11_BIND_RENDER_TARGET } else { both })?;
            let extra = hdr || !look.plain();
            let mid = match (yuv, extra) {
                (false, _) => src.clone(),
                (_, false) => dst.clone(),
                _ => texture(&g.d3d, (w, h), if hdr { DXGI_FORMAT_R10G10B10A2_UNORM } else { DXGI_FORMAT_B8G8R8A8_UNORM }, both)?,
            };
            let bad = || Error::from(E_FAIL);
            let turn = if yuv {
                let vd: ID3D11VideoDevice = g.d3d.cast()?;
                let vc: ID3D11VideoContext1 = dc.cast()?;
                let one = DXGI_RATIONAL { Numerator: 1, Denominator: 1 };
                let en = vd.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                    InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                    InputFrameRate: one,
                    InputWidth: w,
                    InputHeight: h,
                    OutputFrameRate: one,
                    OutputWidth: w,
                    OutputHeight: h,
                    Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                })?;
                let vp = vd.CreateVideoProcessor(&en, 0)?;
                let (mut from, mut to) = (None, None);
                let d = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC { ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D, ..Default::default() };
                vd.CreateVideoProcessorInputView(&src, &en, &d, Some(&mut from))?;
                let d = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
                vd.CreateVideoProcessorOutputView(&mid, &en, &d, Some(&mut to))?;
                // «Улучшения» драйвера меняют цвета.
                vc.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
                let (a, b) = colors(if hdr { HDR } else if hd { DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709 } else { DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601 }, hdr);
                vc.VideoProcessorSetStreamColorSpace1(&vp, 0, a);
                vc.VideoProcessorSetOutputColorSpace1(&vp, b);
                Some(Turn { vc, vp, from: from.ok_or_else(bad)?, to: to.ok_or_else(bad)? })
            } else {
                None
            };
            let fine = if extra || !yuv {
                let (mut a, mut b) = (None, None);
                g.d3d.CreateShaderResourceView(&mid, None, Some(&mut a))?;
                g.d3d.CreateRenderTargetView(&dst, None, Some(&mut b))?;
                Some((a.ok_or_else(bad)?, Shader::new(&g.d3d)?, b.ok_or_else(bad)?))
            } else {
                None
            };
            let p = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            };
            let bmp = g.dc.CreateBitmapFromDxgiSurface(&dst.cast::<IDXGISurface>()?, Some(&p))?;
            let row = w * if !yuv { 4 } else if hdr { 2 } else { 1 };
            let bytes = row as usize * h as usize * if yuv { 3 } else { 2 } / 2;
            Ok(Yuv { lock: g.d3d.cast()?, dc, src, turn, fine, look: Cell::new(look), tone, bmp, row, bytes, size: (w, h) })
        }
    }

    /// Умеет ли менять картинку: без этого лишнюю текстуру не держим.
    pub fn is_fine(&self) -> bool {
        self.fine.is_some()
    }

    /// Новый кадр: после вызова он в bmp.
    pub fn put(&self, px: &[u8]) -> bool {
        if px.len() < self.bytes {
            return false;
        }
        unsafe {
            self.lock.Enter();
            self.dc.UpdateSubresource(&self.src, 0, None, px.as_ptr() as _, self.row, self.row * self.size.1);
            self.lock.Leave();
        }
        self.again()
    }

    /// Перерисовывает последний кадр.
    pub fn again(&self) -> bool {
        unsafe {
            self.lock.Enter();
            let mut r = Ok(());
            if let Some(t) = &self.turn {
                let mut s = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(Some(t.from.clone())), ..Default::default() };
                r = t.vc.VideoProcessorBlt(&t.vp, &t.to, 0, std::slice::from_ref(&s));
                ManuallyDrop::drop(&mut s.pInputSurface);
            }
            if let Some((a, sh, b)) = &self.fine {
                sh.draw(a, b, self.size, self.look.get(), self.tone, false);
            }
            self.lock.Leave();
            r.is_ok()
        }
    }
}

/// Метка для всего, что с цветами BT.2020: другую драйверы не берут, а яркость
/// видеопроцессор при ней не трогает.
pub const HDR: DXGI_COLOR_SPACE_TYPE = DXGI_COLOR_SPACE_YCBCR_STUDIO_G2084_LEFT_P2020;

/// Цвета на входе и выходе видеопроцессора. HDR он только переводит в RGB,
/// а яркость сжимает наш шейдер: драйверы делают это по-разному.
pub fn colors(from: DXGI_COLOR_SPACE_TYPE, hdr: bool) -> (DXGI_COLOR_SPACE_TYPE, DXGI_COLOR_SPACE_TYPE) {
    (from, if hdr { DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020 } else { DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709 })
}
