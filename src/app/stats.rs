//! Окошко статистики.

use super::*;

impl App {
    pub(super) fn toggle_stats(&mut self) {
        self.decoders = None;
        if self.stats.take().is_none() {
            self.decoders = Some(Decoders::find(&self.g.d3d));
            self.stats = Some(vec![]);
            self.watch = Watch::default();
            self.ask_info();
            self.update_stats();
        }
        self.dirty = true;
        self.tick();
    }

    /// Кодек музыки обычно не нужен, поэтому узнаём его, только когда статистика открыта.
    /// У видео сведения приходят вместе с дорожками.
    pub(super) fn ask_info(&mut self) {
        if self.stats.is_some() && self.info.is_none() && self.kind == Kind::Audio && ff::available() {
            let (id, p) = (self.id, self.path.clone().unwrap());
            self.spawn(move || Msg::Info { id, info: ff::probe(&p) });
        }
    }

    /// Считает, насколько видеодекодер был занят этим файлом с прошлого раза.
    pub(super) fn watch_decoder(&mut self, own: HANDLE) {
        let Some(d) = &self.decoders else { return };
        let sum = match &self.engine {
            // Звуковой ffmpeg видеокарту не трогает, и ответа про него нет.
            Engine::Ff(f) => f.processes().filter_map(|p| d.busy(p)).reduce(|a, b| a + b),
            _ => d.busy(own),
        };
        // На паузе и во время перемотки выводов не делаем.
        self.watch.add(sum, self.stats_at.elapsed().as_secs_f64(), self.playing && self.ready && self.seek_to.is_none());
    }

    /// Кто сейчас декодирует видео.
    pub(super) fn decoding(&self) -> Decoding {
        match &self.engine {
            // Тут знаем точно: сами запускали ffmpeg без видеокарты.
            Engine::Ff(f) if !f.hardware() => Decoding::Cpu,
            _ => self.watch.state(),
        }
    }

    pub(super) fn update_stats(&mut self) {
        if self.stats.is_none() {
            return;
        }
        let own = unsafe { windows::Win32::System::Threading::GetCurrentProcess() };
        self.watch_decoder(own);
        self.stats_at = Instant::now();
        self.dirty = true;
        let rate = |f: f64| trf("fps", &[&((f * 100.0).round() / 100.0)]);
        let mb = |b: usize| trf("mb", &[&format!("{:.0}", b as f64 / 1048576.0)]);
        let codec = |s: &str| match s {
            "h264" => "H264".into(),
            "hevc" => "H265 (HEVC)".into(),
            "mpeg4" => "MPEG-4".into(),
            "mpeg2video" => "MPEG-2".into(),
            "vorbis" => "Vorbis".into(),
            "opus" => "Opus".into(),
            s if s.starts_with("pcm_") => "PCM".into(),
            s => s.to_uppercase(),
        };
        let mut v: Vec<(&'static str, String)> = vec![];
        let mut rest: Vec<(&'static str, String)> = vec![];
        let size = self.stamp.map_or(0, |s| s.0);
        let flow = |b: u32| (b > 0).then(|| lang::dec(&trf("mbps", &[&format!("{:.*}", if b < 1_000_000 { 2 } else { 1 }, b as f64 / 1e6)])));
        let mut about = String::new();
        let len = |b: u64| if b >= 1 << 30 { trf("gb", &[&format!("{:.2}", b as f64 / 1073741824.0)]) } else { trf("mb", &[&format!("{:.1}", b as f64 / 1048576.0)]) };
        let inside = |a: &ff::Track| {
            let more = [Some(a.ways.clone()).filter(|w| !w.is_empty()), (a.hz > 0).then(|| lang::dec(&format!("{} kHz", a.hz as f64 / 1000.0))), flow(a.bps)];
            [Some(codec(&a.codec)), Some(a.label.to_string())].into_iter().chain(more).flatten().collect::<Vec<_>>().join("  ·  ")
        };
        if self.is_media() {
            v.push((tr("st_engine"), match &self.engine { Engine::Mf(m) if m.is_own() => "Blik", Engine::Mf(_) => "Windows (Media Foundation)", _ => "FFmpeg" }.into()));
            if self.has_video {
                let full = match (&self.engine, &self.info) {
                    (Engine::Mf(m), _) if m.size.0 > 0 => m.size,
                    (_, Some(i)) => i.full,
                    _ => (0, 0),
                };
                let mut s = format!("{}×{}", full.0, full.1);
                if let Some(i) = self.info.as_ref().filter(|i| i.video) {
                    s = format!("{}  ·  {s}  ·  {}", codec(&i.codec), rate(i.full_fps));
                    let bits = [("p010", "10 bit"), ("10", "10 bit"), ("p012", "12 bit"), ("12", "12 bit"), ("p016", "16 bit"), ("16", "16 bit")].iter().find(|(k, _)| i.pix.trim_end_matches(['l', 'b', 'e']).ends_with(k)).map_or("8 bit", |x| x.1);
                    let full = ["422", "444", "440", "411"].into_iter().find(|k| i.pix.contains(k)).map(|k| format!("{}:{}:{}", &k[..1], &k[1..2], &k[2..]));
                    let more = [Some(i.profile.clone()).filter(|p| !p.is_empty()), Some(bits.into()), full, flow(i.bps)];
                    about = more.into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
                }
                match self.info.as_ref().map(|i| i.tone) {
                    Some(Tone::Pq(_)) => s += "  ·  HDR10",
                    Some(Tone::Hlg) => s += "  ·  HLG",
                    _ => {}
                }
                v.push((tr("st_video"), s));
                if !about.is_empty() {
                    v.push(("", about));
                }
                if let Engine::Ff(f) = &self.engine
                    && ((f.info.w, f.info.h) != f.info.full || f.info.fps != f.info.full_fps)
                {
                    // Через канал идут несжатые кадры, поэтому большое видео уменьшаем.
                    v.push((tr("st_out"), format!("{}×{}  ·  {}", f.info.w, f.info.h, rate(f.info.fps))));
                }
                {
                    let s = match self.decoding() {
                        Decoding::Card(l) => trf("dec_card", &[&(l * 100.0).clamp(1.0, 100.0).round()]),
                        Decoding::Cpu => tr("dec_cpu").into(),
                        Decoding::Wait => tr("dec_wait").into(),
                        Decoding::Unknown => tr("dec_none").into(),
                    };
                    v.push((tr("st_dec"), s));
                }
            }
            // Сначала то, что звучит, потом остальные дорожки.
            if let Some(a) = self.audios.get(self.audio).filter(|a| a.file.is_some()) {
                v.push((tr("sound"), format!("{}  ·  {}", tr("ext_file"), a.label)));
            } else if let Some(a) = self.info.as_ref().and_then(|i| i.audios.get(self.audio)) {
                v.push((tr("sound"), inside(a)));
            }
            let d = self.duration();
            v.push((tr("st_file"), if d > 1.0 { format!("{}  ·  {}", len(size), trf("mbps", &[&format!("{:.1}", size as f64 * 8.0 / d / 1e6)])) } else { len(size) }));
            if let Engine::Mf(m) = &self.engine
                && self.has_video
                && let Some((shown, lost)) = m.frames()
            {
                v.push((tr("st_frames"), trf("frames", &[&shown, &lost])));
            }
        } else if let Some(p) = &self.photo {
            let s = unsafe { p.bmp.GetPixelSize() };
            v.push((tr("st_photo"), format!("{}×{}  ·  {}", p.size.0, p.size.1, len(size))));
            v.push((tr("st_loaded"), format!("{}×{}", s.width, s.height)));
        }
        let own = files::memory(own);
        v.push((tr("st_mem"), match &self.engine {
            Engine::Ff(f) => format!("{}  +  FFmpeg {}", mb(own), mb(f.processes().map(files::memory).sum())),
            Engine::Mf(_) if let Some(e) = &self.ext => format!("{}  +  FFmpeg {}", mb(own), mb(e.processes().map(files::memory).sum())),
            _ => mb(own),
        }));
        if let Some(i) = self.info.as_ref().filter(|_| self.is_media()) {
            // Всё остальное, что есть в файле: в низком окне хвост просто не поместится.
            let more = i.audios.iter().enumerate().filter(|(n, _)| *n != self.audio || self.audios.get(*n).is_some_and(|a| a.file.is_some()));
            let subs = i.subs.iter().map(|t| format!("{}  ·  {}", codec(&t.codec).replace("HDMV_PGS_SUBTITLE", "PGS").replace("DVD_SUBTITLE", "VobSub").replace("SUBRIP", "SRT"), t.label));
            rest.extend(more.map(|(_, t)| inside(t)).enumerate().map(|(k, s)| (if k == 0 { tr("tracks_more") } else { "" }, s)));
            rest.extend(subs.enumerate().map(|(k, s)| (if k == 0 { tr("subs") } else { "" }, s)));
        }
        let [a, b] = self.opened;
        let (all, by) = (a.0 + b.0, a.1 + b.1);
        if all > 0 {
            v.push(("FFmpeg", trf("ff_used", &[&by, &all])));
        }
        v.extend(rest);
        let sums = [tr("st_file"), tr("st_photo"), tr("st_video"), tr("st_out")];
        for s in v.iter_mut().filter(|s| sums.contains(&s.0)) {
            s.1 = lang::dec(&s.1);
        }
        self.stats = Some(v);
    }
}
