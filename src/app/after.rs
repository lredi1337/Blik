//! Что делать, когда всё закончилось, и команды из строки запуска.

use super::*;

/// Сколько секунд даём передумать, прежде чем усыпить или выключить компьютер.
const WARN: u64 = 30;

/// Просьбы из строки запуска. Понимаем и «--start=1:30», и «--start 1:30» не путаем с файлом.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Wish {
    pub start: Option<f64>,
    pub volume: Option<f32>,
    pub rate: Option<usize>,
    pub paused: bool,
    pub mute: bool,
    pub looped: bool,
    pub full: bool,
    /// Закрыть плеер, когда всё доиграет.
    pub close: bool,
    /// Открыть новое окно, даже если Blik уже запущен.
    pub new: bool,
}

/// «90», «1:30» или «1:02:03».
fn time(s: &str) -> Option<f64> {
    let v: Vec<f64> = s.split(':').map(|p| p.parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0)).collect::<Option<_>>()?;
    (v.len() <= 3).then(|| v.iter().fold(0.0, |a, b| a * 60.0 + b))
}

impl Wish {
    /// false: такой команды нет.
    pub fn add(&mut self, s: &str) -> bool {
        let Some(s) = s.strip_prefix("--") else { return false };
        let (name, v) = s.split_once('=').unwrap_or((s, ""));
        match name {
            "start" => self.start = time(v),
            "volume" => self.volume = v.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| (v / 100.0).clamp(0.0, 1.0)),
            "speed" => self.rate = v.parse::<f64>().ok().filter(|v| v.is_finite()).map(|v| (0..SPEEDS.len()).min_by(|a, b| (SPEEDS[*a] - v).abs().total_cmp(&(SPEEDS[*b] - v).abs())).unwrap_or(2)),
            "paused" => self.paused = true,
            "mute" => self.mute = true,
            "loop" => self.looped = true,
            "fullscreen" => self.full = true,
            "close" => self.close = true,
            "new" => self.new = true,
            _ => return false,
        }
        true
    }
}

impl App {
    /// Выполняет просьбы; звать до открытия файла first.
    pub fn grant(&mut self, w: Wish, first: Option<&Path>) {
        self.close_after = w.close;
        if let Some(v) = w.volume {
            self.volume = v;
        }
        self.muted |= w.mute;
        self.looped |= w.looped;
        self.start_rate = w.rate;
        if w.full && !self.full {
            self.set_full(true);
        }
        if let Some(p) = first
            && (w.start.is_some() || w.paused)
        {
            // Ноль значит «как обычно», поэтому начало файла просим отрицательным числом.
            let t = w.start.map_or(0.0, |t| if t > 0.0 { t } else { -1.0 });
            self.back = Some((p.into(), t, !w.paused));
        }
    }

    /// Доиграло всё, что было. true: дальше делать нечего.
    pub(super) fn all_over(&mut self) -> bool {
        let what = self.opts[set::AFTER];
        if self.close_after || what == 2 {
            self.rest();
            self.acts.push(Act::Close);
            return true;
        }
        match what {
            1 => {
                let first = self.first_again();
                match first.filter(|p| Some(p) != self.path.as_ref()) {
                    Some(p) => self.visit(&p, false),
                    None => self.play(),
                }
                true
            }
            3 | 4 => {
                self.rest();
                self.leaving = Some((what == 4, Instant::now() + Duration::from_secs(WARN)));
                self.check_leave();
                true
            }
            _ => false,
        }
    }

    /// С чего начать заново: очередь сначала, музыку с первого трека папки, фильм с начала.
    fn first_again(&self) -> Option<PathBuf> {
        let good = |p: &&PathBuf| if self.own_list { files::kind(p) != Some(Kind::Image) } else { files::kind(p) == Some(Kind::Audio) };
        if !self.own_list && self.kind != Kind::Audio {
            return None;
        }
        let v: Vec<PathBuf> = self.list.iter().filter(good).cloned().collect();
        files::quick(files::WAIT * 2, move || v.into_iter().find(|p| p.is_file())).flatten()
    }

    /// Раз в секунду говорит, сколько осталось до сна или выключения.
    pub(super) fn check_leave(&mut self) {
        let stop = || unsafe {
            let _ = KillTimer(Some(self.hwnd), T_LEAVE);
        };
        let Some((off, at)) = self.leaving else { return stop() };
        let left = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil() as u64;
        if left == 0 {
            stop();
            self.leaving = None;
            return self.acts.push(Act::Power { off });
        }
        unsafe { SetTimer(Some(self.hwnd), T_LEAVE, 1000, None) };
        self.toast = Some((trf(if off { "leave_off" } else { "leave_sleep" }, &[&left]), Instant::now()));
        self.dirty = true;
        self.tick();
    }

    /// Человек здесь: компьютер не трогаем. true: было что отменять.
    pub(super) fn stay(&mut self) -> bool {
        let was = self.leaving.take().is_some();
        if was {
            self.say(tr("leave_no"));
        }
        was
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_wishes() {
        let mut w = Wish::default();
        for s in ["--start=1:02:03", "--volume=250", "--speed=1.4", "--paused", "--fullscreen"] {
            assert!(w.add(s), "{s}");
        }
        assert_eq!(w, Wish { start: Some(3723.0), volume: Some(1.0), rate: SPEEDS.iter().position(|s| *s == 1.5), paused: true, full: true, ..Wish::default() });
        assert!(!w.add("--strange") && !w.add("C:\\film.mkv") && !w.add("-start=5"));
        assert!(w.add("--start=abc"));
        assert_eq!(w.start, None);
        assert_eq!((time("90"), time("1:30"), time("1:2:3:4"), time("-5"), time("inf")), (Some(90.0), Some(90.0), None, None, None));
    }
}
