//! Работает ли блок видеодекодера видеокарты. Спрашиваем драйвер напрямую: счётчики
//! производительности в облегчённых сборках Windows отключены.

use windows::Wdk::Graphics::Direct3D::*;
use windows::Win32::Foundation::{HANDLE, LUID};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::{IDXGIAdapter, IDXGIDevice, IDXGIFactory};
use windows::core::Interface;

/// Декодеры всех видеокарт: карта и номер узла.
pub struct Decoders(Vec<(LUID, u32)>);

impl Decoders {
    pub fn find(dev: &ID3D11Device) -> Decoders {
        let mut v = vec![];
        let _ = (|| -> windows::core::Result<()> {
            unsafe {
                let own: IDXGIAdapter = dev.cast::<IDXGIDevice>()?.GetAdapter()?;
                let f: IDXGIFactory = own.GetParent()?;
                for i in 0.. {
                    let luid = f.EnumAdapters(i)?.GetDesc()?.AdapterLuid;
                    let mut o = D3DKMT_OPENADAPTERFROMLUID { AdapterLuid: luid, ..Default::default() };
                    if D3DKMTOpenAdapterFromLuid(&mut o).is_err() {
                        continue;
                    }
                    for n in 0..nodes(luid) {
                        let mut m = D3DKMT_NODEMETADATA { NodeOrdinalAndAdapterIndex: n, ..Default::default() };
                        let mut q = D3DKMT_QUERYADAPTERINFO {
                            hAdapter: o.hAdapter,
                            Type: KMTQAITYPE_NODEMETADATA,
                            pPrivateDriverData: &mut m as *mut _ as _,
                            PrivateDriverDataSize: size_of::<D3DKMT_NODEMETADATA>() as u32,
                        };
                        let ok = D3DKMTQueryAdapterInfo(&mut q).is_ok();
                        // Структура упакована, поэтому поле копируем.
                        let kind = m.NodeData.EngineType;
                        if ok && kind == DXGK_ENGINE_TYPE_VIDEO_DECODE {
                            v.push((luid, n));
                        }
                    }
                    let _ = D3DKMTCloseAdapter(&D3DKMT_CLOSEADAPTER { hAdapter: o.hAdapter });
                }
            }
            Ok(())
        })();
        Decoders(v)
    }

    /// Сколько декодеры работали на этот процесс, в секундах; None, если драйвер не ответил.
    pub fn busy(&self, process: HANDLE) -> Option<f64> {
        let one = |(luid, node): &(LUID, u32)| unsafe {
            let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_PROCESS_NODE, AdapterLuid: *luid, hProcess: process, ..Default::default() };
            q.Anonymous.QueryProcessNode = D3DKMT_QUERYSTATISTICS_QUERY_NODE { NodeId: *node };
            D3DKMTQueryStatistics(&raw mut q).is_ok().then(|| q.QueryResult.ProcessNodeInformation.RunningTime)
        };
        self.0.iter().filter_map(one).reduce(|a, b| a + b).map(|t| t as f64 / 1e7)
    }
}

/// Кто декодирует видео.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Decoding {
    /// Видеокарта; доля времени, когда её декодер занят.
    Card(f64),
    Cpu,
    /// Замеров пока мало.
    Wait,
    Unknown,
}

/// Последние замеры загрузки декодера, по одному в секунду.
#[derive(Default)]
pub struct Watch {
    old: Option<f64>,
    v: Vec<f64>,
    /// Сколько раз подряд драйвер не ответил.
    miss: u32,
}

impl Watch {
    /// total: время работы декодера с начала; None, если узнать не удалось.
    /// dt: секунды с прошлого раза; sure: всё это время видео действительно шло.
    pub fn add(&mut self, total: Option<f64>, dt: f64, sure: bool) {
        self.miss = if total.is_some() { 0 } else { self.miss + 1 };
        // Меньше прежнего бывает после перемотки: у ffmpeg это новый процесс.
        if let (Some(a), Some(b)) = (self.old, total)
            && sure
            && dt > 0.5
            && b >= a
        {
            self.v.push((b - a) / dt);
            if self.v.len() > 5 {
                self.v.remove(0);
            }
        }
        self.old = total;
    }

    pub fn state(&self) -> Decoding {
        let sum: f64 = self.v.iter().sum();
        match self.v.len() {
            _ if self.miss >= 3 => Decoding::Unknown,
            // Декодер работает рывками: один пустой замер ещё ничего не значит.
            n if sum > 0.0 => Decoding::Card(sum / n as f64),
            n if n >= 4 => Decoding::Cpu,
            _ => Decoding::Wait,
        }
    }
}

unsafe fn nodes(luid: LUID) -> u32 {
    unsafe {
        let mut q = D3DKMT_QUERYSTATISTICS { Type: D3DKMT_QUERYSTATISTICS_ADAPTER, AdapterLuid: luid, ..Default::default() };
        if D3DKMTQueryStatistics(&raw mut q).is_ok() { q.QueryResult.AdapterInformation.NodeCount.min(64) } else { 0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn state(v: &[(Option<f64>, bool)]) -> Decoding {
        let mut w = Watch::default();
        v.iter().for_each(|&(t, sure)| w.add(t, 1.0, sure));
        w.state()
    }
    #[test]
    fn tells_who_decodes() {
        let on = |v: &[f64]| state(&v.iter().map(|t| (Some(*t), true)).collect::<Vec<_>>());
        assert_eq!((on(&[5.0]), on(&[5.0, 5.0, 5.0])), (Decoding::Wait, Decoding::Wait));
        assert_eq!(on(&[5.0; 5]), Decoding::Cpu);
        assert_eq!(on(&[5.0, 5.0, 5.0, 5.0, 5.5]), Decoding::Card(0.125));
        // Декодер замолчал: старые замеры забываются.
        assert_eq!(on(&[1.0, 2.0, 2.0, 2.0, 2.0, 2.0, 2.0]), Decoding::Cpu);
        assert_eq!(state(&[(None, true); 3]), Decoding::Unknown);
        assert_eq!(state(&[(Some(1.0), false); 9]), Decoding::Wait);
        // Новый процесс ffmpeg начинает счёт заново.
        assert_eq!(on(&[9.0, 0.5, 1.0]), Decoding::Card(0.5));
    }
}
