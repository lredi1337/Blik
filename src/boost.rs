//! Громкость выше 100% с ограничителем пиков и сдвиг звука. Для Media Foundation
//! это эффект внутри движка: сам он не умеет ни того, ни другого.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::*;

/// Усиливает звук, а громкие места прижимает, чтобы не хрипело.
pub struct Limiter {
    g: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Limiter { g: 1.0 }
    }
}

impl Limiter {
    pub fn run(&mut self, frame: &mut [f32], boost: f32, rate: u32) {
        let peak = frame.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        // Прижимает мгновенно, отпускает примерно за 0,2 с.
        let up = self.g + (boost - self.g) * (5.0 / rate as f32);
        self.g = up.min(boost).min(0.98 / peak.max(1e-6));
        frame.iter_mut().for_each(|x| *x *= self.g);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Fmt {
    float: bool,
    ch: usize,
    rate: u32,
}

struct State {
    input: Option<(IMFMediaType, Fmt)>,
    output: Option<IMFMediaType>,
    queue: VecDeque<IMFSample>,
    lim: Limiter,
    fx: crate::fx::Fx,
    /// Поток начинается заново: сдвиг применяется с первого сэмпла.
    fresh: bool,
    /// Действующий сдвиг в единицах 100 нс.
    shift: i64,
    /// Сколько кадров звука ещё выбросить, чтобы он шёл раньше.
    skip: usize,
    /// Где должен начаться следующий сэмпл.
    next: i64,
}

impl Default for State {
    fn default() -> Self {
        State { input: None, output: None, queue: VecDeque::new(), lim: Limiter::default(), fx: Default::default(), fresh: true, shift: 0, skip: 0, next: 0 }
    }
}

// Типы и сэмплы Media Foundation можно передавать между потоками.
unsafe impl Send for State {}

#[implement(IMFTransform)]
pub struct Boost {
    boost: Arc<AtomicU32>,
    /// Сдвиг звука в мс; больше нуля: звук позже.
    delay: Arc<AtomicI32>,
    st: Mutex<State>,
}

impl Boost {
    pub fn new(boost: Arc<AtomicU32>, delay: Arc<AtomicI32>) -> IMFTransform {
        Boost { boost, delay, st: Mutex::default() }.into()
    }
}

fn err<T>(h: HRESULT) -> Result<T> {
    Err(h.into())
}

fn format(t: &IMFMediaType) -> Result<Fmt> {
    unsafe {
        let sub = t.GetGUID(&MF_MT_SUBTYPE)?;
        let bits = t.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)?;
        let float = sub == MFAudioFormat_Float && bits == 32;
        if t.GetGUID(&MF_MT_MAJOR_TYPE)? != MFMediaType_Audio || !(float || sub == MFAudioFormat_PCM && bits == 16) {
            return err(MF_E_INVALIDMEDIATYPE);
        }
        let ch = t.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?.max(1) as usize;
        Ok(Fmt { float, ch, rate: t.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?.max(1) })
    }
}

fn silence(f: Fmt, time: i64, ms: i64) -> Result<IMFSample> {
    let bytes = (f.rate as i64 * ms / 1000) as u32 * f.ch as u32 * if f.float { 4 } else { 2 };
    unsafe {
        let b = MFCreateMemoryBuffer(bytes)?;
        let mut p = std::ptr::null_mut();
        b.Lock(&mut p, None, None)?;
        p.write_bytes(0, bytes as usize);
        b.Unlock()?;
        b.SetCurrentLength(bytes)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&b)?;
        s.SetSampleTime(time)?;
        s.SetSampleDuration(ms * 10_000)?;
        Ok(s)
    }
}

fn partial(i: u32) -> Result<IMFMediaType> {
    let sub = match i {
        0 => MFAudioFormat_Float,
        1 => MFAudioFormat_PCM,
        _ => return err(MF_E_NO_MORE_TYPES),
    };
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &sub)?;
        Ok(t)
    }
}

impl State {
    /// Ставит сэмпл в очередь со сдвигом: впереди тишина или без выброшенного начала.
    fn push(&mut self, s: IMFSample, delay: i32) -> Result<()> {
        let Some((_, f)) = self.input else { return err(MF_E_TRANSFORM_TYPE_NOT_SET) };
        unsafe {
            let (t, len) = (s.GetSampleTime().unwrap_or(self.next), s.GetSampleDuration().unwrap_or(0));
            // Скачок времени больше полсекунды: это перемотка.
            if self.fresh || (t - self.next).abs() > 5_000_000 {
                self.fresh = false;
                (self.shift, self.skip) = (0, 0);
            }
            // Сдвиг меняется на ходу, время на выходе остаётся непрерывным.
            let more = delay as i64 - self.shift / 10_000;
            if more != 0 {
                let rate = f.rate as i64;
                let mut at = t + self.shift + self.skip as i64 * 10_000_000 / rate;
                self.shift = delay as i64 * 10_000;
                let skip = self.skip as i64 - more * rate / 1000;
                self.skip = skip.max(0) as usize;
                let mut ms = (-skip).max(0) * 1000 / rate;
                while ms > 0 {
                    let n = ms.min(100);
                    self.queue.push_back(silence(f, at, n)?);
                    at += n * 10_000;
                    ms -= n;
                }
            }
            self.next = t + len;
            if self.shift == 0 && self.skip == 0 {
                self.queue.push_back(s);
                return Ok(());
            }
            let mut at = t + self.shift;
            if self.skip > 0 {
                let b = s.ConvertToContiguousBuffer()?;
                let frame = f.ch * if f.float { 4 } else { 2 };
                let n = b.GetCurrentLength()? as usize / frame;
                let cut = self.skip.min(n);
                self.skip -= cut;
                if cut == n {
                    return Ok(());
                }
                let mut p = std::ptr::null_mut();
                b.Lock(&mut p, None, None)?;
                std::ptr::copy(p.add(cut * frame), p, (n - cut) * frame);
                b.Unlock()?;
                b.SetCurrentLength(((n - cut) * frame) as u32)?;
                let gone = cut as i64 * 10_000_000 / f.rate as i64;
                at += gone;
                s.SetSampleDuration(len - gone)?;
            }
            s.SetSampleTime(at)?;
            self.queue.push_back(s);
        }
        Ok(())
    }

    fn shape(&mut self, v: &mut [f32], boost: f32, f: Fmt) {
        if self.fx.ready(f.ch, f.rate) {
            self.fx.run(v);
        }
        v.chunks_exact_mut(f.ch).for_each(|c| self.lim.run(c, boost, f.rate));
    }

    fn process(&mut self, s: &IMFSample, boost: f32) -> Result<()> {
        let Some((_, f)) = self.input else { return err(MF_E_TRANSFORM_TYPE_NOT_SET) };
        unsafe {
            let b = s.ConvertToContiguousBuffer()?;
            let (mut p, mut n) = (std::ptr::null_mut(), 0);
            b.Lock(&mut p, None, Some(&mut n))?;
            if f.float {
                let v = std::slice::from_raw_parts_mut(p as *mut f32, n as usize / 4);
                self.shape(v, boost, f);
            } else {
                let v = std::slice::from_raw_parts_mut(p as *mut i16, n as usize / 2);
                let mut t: Vec<f32> = v.iter().map(|x| *x as f32 / 32768.0).collect();
                self.shape(&mut t, boost, f);
                v.iter_mut().zip(&t).for_each(|(a, b)| *a = (b * 32767.0) as i16);
            }
            b.Unlock()
        }
    }
}

impl IMFTransform_Impl for Boost_Impl {
    fn GetStreamLimits(&self, a: *mut u32, b: *mut u32, c: *mut u32, d: *mut u32) -> Result<()> {
        unsafe { [a, b, c, d].into_iter().filter(|p| !p.is_null()).for_each(|p| *p = 1) };
        Ok(())
    }
    fn GetStreamCount(&self, a: *mut u32, b: *mut u32) -> Result<()> {
        unsafe { [a, b].into_iter().filter(|p| !p.is_null()).for_each(|p| *p = 1) };
        Ok(())
    }
    fn GetStreamIDs(&self, _: u32, _: *mut u32, _: u32, _: *mut u32) -> Result<()> {
        err(E_NOTIMPL)
    }
    fn GetInputStreamInfo(&self, _: u32, i: *mut MFT_INPUT_STREAM_INFO) -> Result<()> {
        let flags = (MFT_INPUT_STREAM_WHOLE_SAMPLES.0 | MFT_INPUT_STREAM_PROCESSES_IN_PLACE.0) as u32;
        unsafe { *i = MFT_INPUT_STREAM_INFO { dwFlags: flags, ..Default::default() } };
        Ok(())
    }
    fn GetOutputStreamInfo(&self, _: u32) -> Result<MFT_OUTPUT_STREAM_INFO> {
        let flags = (MFT_OUTPUT_STREAM_WHOLE_SAMPLES.0 | MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0) as u32;
        Ok(MFT_OUTPUT_STREAM_INFO { dwFlags: flags, ..Default::default() })
    }
    fn GetAttributes(&self) -> Result<IMFAttributes> {
        err(E_NOTIMPL)
    }
    fn GetInputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        err(E_NOTIMPL)
    }
    fn GetOutputStreamAttributes(&self, _: u32) -> Result<IMFAttributes> {
        err(E_NOTIMPL)
    }
    fn DeleteInputStream(&self, _: u32) -> Result<()> {
        err(E_NOTIMPL)
    }
    fn AddInputStreams(&self, _: u32, _: *const u32) -> Result<()> {
        err(E_NOTIMPL)
    }
    fn GetInputAvailableType(&self, _: u32, i: u32) -> Result<IMFMediaType> {
        partial(i)
    }
    fn GetOutputAvailableType(&self, _: u32, i: u32) -> Result<IMFMediaType> {
        // Звук на выходе того же вида, что на входе.
        match &self.st.lock().unwrap().input {
            Some((t, _)) if i == 0 => Ok(t.clone()),
            Some(_) => err(MF_E_NO_MORE_TYPES),
            None => partial(i),
        }
    }
    fn SetInputType(&self, _: u32, t: Ref<IMFMediaType>, flags: u32) -> Result<()> {
        let new = t.as_ref().map(|t| Ok::<_, Error>((t.clone(), format(t)?))).transpose()?;
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            let mut s = self.st.lock().unwrap();
            if !s.queue.is_empty() {
                return err(MF_E_NOTACCEPTING);
            }
            s.input = new;
        }
        Ok(())
    }
    fn SetOutputType(&self, _: u32, t: Ref<IMFMediaType>, flags: u32) -> Result<()> {
        let f = t.as_ref().map(format).transpose()?;
        let mut s = self.st.lock().unwrap();
        if let (Some(f), Some((_, i))) = (f, &s.input)
            && f != *i
        {
            return err(MF_E_INVALIDMEDIATYPE);
        }
        if flags & MFT_SET_TYPE_TEST_ONLY.0 as u32 == 0 {
            s.output = t.as_ref().cloned();
        }
        Ok(())
    }
    fn GetInputCurrentType(&self, _: u32) -> Result<IMFMediaType> {
        self.st.lock().unwrap().input.as_ref().map(|t| t.0.clone()).ok_or(MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetOutputCurrentType(&self, _: u32) -> Result<IMFMediaType> {
        self.st.lock().unwrap().output.clone().ok_or(MF_E_TRANSFORM_TYPE_NOT_SET.into())
    }
    fn GetInputStatus(&self, _: u32) -> Result<u32> {
        Ok(if self.st.lock().unwrap().queue.is_empty() { MFT_INPUT_STATUS_ACCEPT_DATA.0 as u32 } else { 0 })
    }
    fn GetOutputStatus(&self) -> Result<u32> {
        Ok(if self.st.lock().unwrap().queue.is_empty() { 0 } else { MFT_OUTPUT_STATUS_SAMPLE_READY.0 as u32 })
    }
    fn SetOutputBounds(&self, _: i64, _: i64) -> Result<()> {
        err(E_NOTIMPL)
    }
    fn ProcessEvent(&self, _: u32, _: Ref<IMFMediaEvent>) -> Result<()> {
        err(E_NOTIMPL)
    }
    fn ProcessMessage(&self, m: MFT_MESSAGE_TYPE, _: usize) -> Result<()> {
        if m == MFT_MESSAGE_COMMAND_FLUSH {
            let mut s = self.st.lock().unwrap();
            s.queue.clear();
            s.fresh = true;
        }
        Ok(())
    }
    fn ProcessInput(&self, _: u32, s: Ref<IMFSample>, _: u32) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if !st.queue.is_empty() {
            return err(MF_E_NOTACCEPTING);
        }
        let s = s.ok()?.clone();
        let boost = f32::from_bits(self.boost.load(Relaxed));
        // На обычной громкости звук проходит нетронутым.
        let f = st.input.as_ref().map(|i| i.1);
        if boost > 1.0 || f.is_some_and(|f| st.fx.ready(f.ch, f.rate)) {
            st.process(&s, boost)?;
        }
        st.push(s, self.delay.load(Relaxed))
    }
    fn ProcessOutput(&self, _: u32, n: u32, out: *mut MFT_OUTPUT_DATA_BUFFER, status: *mut u32) -> Result<()> {
        if n == 0 || out.is_null() {
            return err(E_INVALIDARG);
        }
        let mut st = self.st.lock().unwrap();
        let Some(s) = st.queue.pop_front() else { return err(MF_E_TRANSFORM_NEED_MORE_INPUT) };
        unsafe {
            (*out).pSample = ManuallyDrop::new(Some(s));
            (*out).dwStatus = if st.queue.is_empty() { 0 } else { MFT_OUTPUT_DATA_BUFFER_INCOMPLETE.0 as u32 };
            if !status.is_null() {
                *status = 0;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Прогоняет две секунды «пилы» через эффект; отдаёт (время, номер первого кадра, кадров).
    /// На середине сдвиг меняется с первого на второй.
    fn shifted(delay: i32, then: i32) -> Vec<(i64, i64, usize)> {
        unsafe {
            let d = Arc::new(AtomicI32::new(delay));
            let fx = Boost::new(Arc::new(AtomicU32::new(1f32.to_bits())), d.clone());
            let t = partial(0).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 32).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 1).unwrap();
            t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 1000).unwrap();
            fx.SetInputType(0, &t, 0).unwrap();
            fx.SetOutputType(0, &t, 0).unwrap();
            let mut v = vec![];
            for i in 0..100i64 {
                if i == 50 {
                    d.store(then, Relaxed);
                }
                let s = silence(format(&t).unwrap(), i * 200_000, 20).unwrap();
                let b = s.ConvertToContiguousBuffer().unwrap();
                let mut p = std::ptr::null_mut();
                b.Lock(&mut p, None, None).unwrap();
                (0..20).for_each(|k| *(p as *mut f32).add(k) = (i * 20 + k as i64 + 1) as f32);
                b.Unlock().unwrap();
                fx.ProcessInput(0, &s, 0).unwrap();
                loop {
                    let mut o = [MFT_OUTPUT_DATA_BUFFER::default()];
                    let mut st = 0;
                    if fx.ProcessOutput(0, &mut o, &mut st).is_err() {
                        break;
                    }
                    let s = ManuallyDrop::take(&mut o[0].pSample).unwrap();
                    let b = s.ConvertToContiguousBuffer().unwrap();
                    let (mut p, mut n) = (std::ptr::null_mut(), 0);
                    b.Lock(&mut p, None, Some(&mut n)).unwrap();
                    v.push((s.GetSampleTime().unwrap() / 10_000, *(p as *const f32) as i64, n as usize / 4));
                    b.Unlock().unwrap();
                }
            }
            v
        }
    }

    #[test]
    fn shifts_sound() {
        // Кадр номер N (с единицы) без сдвига звучит на N-1 мс.
        for (a, b) in [(0, 0), (250, 250), (-250, -250), (30, -30), (0, 250), (0, -250), (250, -250), (-250, 250), (-30, 0)] {
            let v = shifted(a, b);
            let mut t = 0;
            let mut last = a;
            for (at, first, n) in v {
                assert_eq!(at, t, "непрерывно, {a} -> {b}");
                if first > 0 {
                    last = (at - first + 1) as i32;
                    assert!(last == a || last == b, "{a} -> {b}: кадр {first} в {at}");
                    assert!(first < 1001 || last == b, "{a} -> {b}: кадр {first} ещё по-старому");
                }
                t += n as i64;
            }
            assert_eq!(last, b);
        }
    }
    #[test]
    fn boosts_without_clipping() {
        let mut l = Limiter::default();
        let mut last = 0.0;
        for _ in 0..48000 {
            let mut f = [0.1, -0.05];
            l.run(&mut f, 4.0, 48000);
            last = f[0];
        }
        assert!((last - 0.4).abs() < 0.01, "{last}");
        let mut f = [0.9, -0.9];
        l.run(&mut f, 4.0, 48000);
        assert!(f[0] <= 0.981 && f[1] >= -0.981);
    }
}
