//! Настройка картинки видео на видеокарте: яркость, контраст, цвет, гамма, резкость
//! и перевод HDR10 и HLG в обычный диапазон. Шейдер лежит в look.hlsl.

use crate::settings as set;
use windows::Win32::Foundation::E_FAIL;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::*;

/// Что выбрал пользователь, в шагах от -5 до 5.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Tune {
    pub bright: i8,
    pub contrast: i8,
    pub satur: i8,
    pub gamma: i8,
    pub sharp: i8,
}

impl Tune {
    pub fn new(o: &set::Opts) -> Tune {
        let v = |i: usize| o[i] as i8 - 5;
        Tune { bright: v(set::BRIGHT), contrast: v(set::CONTRAST), satur: v(set::SATUR), gamma: v(set::GAMMA), sharp: v(set::SHARP) }
    }
    /// Менять нечего.
    pub fn plain(&self) -> bool {
        *self == Tune::default()
    }
}

/// Всё, что решает окно о картинке: и настройка цвета, и чем менять размер.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub struct Show {
    pub tune: Tune,
    /// 0: как умеет видеокарта, 1: бикубический, 2: Ланцош.
    pub scale: u8,
    /// Чересстрочное видео: 0 не трогать, 1 разбирать на поля, 2 разбирать любое.
    pub fields: u8,
    /// Экран сейчас показывает HDR.
    pub hdr: bool,
}

/// Как записана яркость.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum Tone {
    #[default]
    Sdr,
    /// HDR10; самое яркое место в нитах.
    Pq(f32),
    Hlg,
    /// Обычная яркость, но цвета BT.2020.
    Wide,
}

#[repr(C)]
struct Consts {
    bright: f32,
    contrast: f32,
    satur: f32,
    gamma: f32,
    texel: [f32; 2],
    sharp: f32,
    kind: f32,
    peak: f32,
    none: [f32; 3],
}

pub struct Shader {
    dev: ID3D11Device,
    dc: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    cb: ID3D11Buffer,
    fit: ID3D11PixelShader,
    fit_cb: ID3D11Buffer,
    /// Готовые веса для ширины и высоты: старый размер, новый, способ.
    tabs: std::cell::RefCell<[Option<Tab>; 2]>,
    near: ID3D11SamplerState,
}

type Tab = ((u32, u32, u8), usize, ID3D11ShaderResourceView);

/// Веса старых точек для каждой новой. В строке номер первой старой точки и сами веса.
fn weights(old: u32, new: u32, kind: u8) -> (usize, Vec<f32>) {
    let step = old as f64 / new as f64;
    // При уменьшении берём больше точек, иначе мелкие детали рябят.
    let (wide, side) = (step.max(1.0), if kind == 1 { 2.0 } else { 3.0 });
    let taps = (2.0 * side * wide).ceil() as usize + 1;
    let of = |x: f64| {
        let x = x.abs();
        if x >= side {
            0.0
        } else if kind == 1 {
            // Кэтмулл-Ром.
            if x < 1.0 { (1.5 * x - 2.5) * x * x + 1.0 } else { ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0 }
        } else if x < 1e-6 {
            1.0
        } else {
            let p = std::f64::consts::PI * x;
            3.0 * p.sin() * (p / 3.0).sin() / (p * p)
        }
    };
    let mut v = Vec::with_capacity((taps + 1) * new as usize);
    for i in 0..new {
        let c = (i as f64 + 0.5) * step - 0.5;
        let a = (c - side * wide).ceil();
        let at = v.len();
        v.push(a as f32);
        v.extend((0..taps).map(|n| of((a + n as f64 - c) / wide) as f32));
        let all: f32 = v[at + 1..].iter().sum();
        v[at + 1..].iter_mut().for_each(|w| *w /= all);
    }
    (taps, v)
}

fn table(d: &ID3D11Device, w: u32, h: u32, v: &[f32]) -> Result<ID3D11ShaderResourceView> {
    let d2 = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_R32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let init = D3D11_SUBRESOURCE_DATA { pSysMem: v.as_ptr() as _, SysMemPitch: w * 4, SysMemSlicePitch: 0 };
    let (mut t, mut s) = (None, None);
    unsafe {
        d.CreateTexture2D(&d2, Some(&init), Some(&mut t))?;
        d.CreateShaderResourceView(t.as_ref().unwrap(), None, Some(&mut s))?;
    }
    s.ok_or(E_FAIL.into())
}

/// Обычная текстура видеокарты.
pub fn texture(d: &ID3D11Device, (w, h): (u32, u32), format: DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
    let d2 = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: bind.0 as u32,
        ..Default::default()
    };
    let mut t = None;
    unsafe { d.CreateTexture2D(&d2, None, Some(&mut t))? };
    t.ok_or(E_FAIL.into())
}

impl Shader {
    pub fn new(d: &ID3D11Device) -> Result<Shader> {
        unsafe {
            let (mut vs, mut ps, mut cb, mut near, mut fit, mut fit_cb) = (None, None, None, None, None, None);
            d.CreateVertexShader(include_bytes!("look_vs.cso"), None, Some(&mut vs))?;
            d.CreatePixelShader(include_bytes!("look_ps.cso"), None, Some(&mut ps))?;
            d.CreatePixelShader(include_bytes!("fit_ps.cso"), None, Some(&mut fit))?;
            let b = D3D11_BUFFER_DESC { ByteWidth: size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() };
            d.CreateBuffer(&b, None, Some(&mut cb))?;
            d.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: 16, ..b }, None, Some(&mut fit_cb))?;
            let s = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                ..Default::default()
            };
            d.CreateSamplerState(&s, Some(&mut near))?;
            let bad = || Error::from(E_FAIL);
            Ok(Shader { dev: d.clone(), tabs: Default::default(), dc: d.GetImmediateContext()?, vs: vs.ok_or_else(bad)?, ps: ps.ok_or_else(bad)?, cb: cb.ok_or_else(bad)?, fit: fit.ok_or_else(bad)?, fit_cb: fit_cb.ok_or_else(bad)?, near: near.ok_or_else(bad)? })
        }
    }

    /// Меняет размер картинки в одну сторону: сначала по ширине, потом по высоте.
    pub fn fit(&self, from: &ID3D11ShaderResourceView, to: &ID3D11RenderTargetView, (w, h): (u32, u32), (old, new): (u32, u32), tall: bool, kind: u8) {
        let key = (old, new, kind);
        let mut tabs = self.tabs.borrow_mut();
        let t = &mut tabs[tall as usize];
        if t.as_ref().is_none_or(|t| t.0 != key) {
            let (taps, v) = weights(old, new, kind);
            *t = table(&self.dev, taps as u32 + 1, new, &v).ok().map(|s| (key, taps, s));
        }
        let Some((_, taps, tab)) = t else { return };
        let c = [old as f32, new as f32, tall as u8 as f32, *taps as f32];
        self.pass(&self.fit, &self.fit_cb, c.as_ptr() as _, (from, Some(tab)), to, (w, h));
    }

    /// Рисует from в to того же размера. Устройство уже захвачено нашим потоком.
    pub fn draw(&self, from: &ID3D11ShaderResourceView, to: &ID3D11RenderTargetView, (w, h): (u32, u32), l: Tune, t: Tone, hdr: bool) {
        let f = |v: i8| v as f32;
        let (kind, peak) = match t {
            Tone::Pq(_) if hdr => (4.0, 0.0),
            Tone::Hlg if hdr => (5.0, 1000.0),
            Tone::Sdr => (0.0, 0.0),
            Tone::Pq(p) => (1.0, p.clamp(203.0, 10000.0)),
            Tone::Hlg => (2.0, 1000.0),
            Tone::Wide => (3.0, 0.0),
        };
        let c = Consts {
            bright: f(l.bright) * 0.05,
            contrast: 1.0 + f(l.contrast) * 0.1,
            satur: 1.0 + f(l.satur) * 0.2,
            gamma: 2f32.powf(-f(l.gamma) * 0.15),
            texel: [1.0 / w as f32, 1.0 / h as f32],
            // В минус картинка смягчается, но не мутнеет.
            sharp: f(l.sharp) * if l.sharp > 0 { 0.3 } else { 0.15 },
            kind,
            peak,
            none: [0.0; 3],
        };
        self.pass(&self.ps, &self.cb, &c as *const _ as _, (from, None), to, (w, h));
    }

    fn pass(&self, ps: &ID3D11PixelShader, cb: &ID3D11Buffer, c: *const std::ffi::c_void, (from, more): (&ID3D11ShaderResourceView, Option<&ID3D11ShaderResourceView>), to: &ID3D11RenderTargetView, (w, h): (u32, u32)) {
        unsafe {
            let d = &self.dc;
            d.ClearState();
            d.UpdateSubresource(cb, 0, None, c, 0, 0);
            d.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            d.VSSetShader(&self.vs, None);
            d.PSSetShader(ps, None);
            d.PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));
            d.PSSetSamplers(0, Some(&[Some(self.near.clone())]));
            d.PSSetShaderResources(0, Some(&[Some(from.clone()), more.cloned()]));
            d.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: w as f32, Height: h as f32, MaxDepth: 1.0, ..Default::default() }]));
            d.OMSetRenderTargets(Some(&[Some(to.clone())]), None);
            d.Draw(3, 0);
            // Текстуры нужны дальше декодеру и Direct2D.
            d.ClearState();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_add_up() {
        for (old, new) in [(3840, 1280), (720, 1920), (1920, 1921), (100, 7), (5, 5)] {
            for kind in [1, 2] {
                let (taps, v) = weights(old, new, kind);
                assert_eq!(v.len(), (taps + 1) * new as usize);
                for (i, l) in v.chunks(taps + 1).enumerate() {
                    assert!((l[1..].iter().sum::<f32>() - 1.0).abs() < 1e-4);
                    // Центр тяжести весов там же, где новая точка.
                    let at: f64 = l[1..].iter().enumerate().map(|(n, w)| (l[0] as f64 + n as f64) * *w as f64).sum();
                    assert!((at - ((i as f64 + 0.5) * old as f64 / new as f64 - 0.5)).abs() < 0.12, "{old} {new} {i} {at}");
                }
            }
        }
    }
}
