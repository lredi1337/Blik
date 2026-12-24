//! Пропуск чёрных и тихих участков. Ищет их FFmpeg, и только если это включили.

use super::*;

impl App {
    /// Запускает поиск для нынешнего файла, если он нужен и ещё не идёт.
    pub(super) fn find_dark(&mut self) {
        if self.opts[set::DARK] == 0 {
            (self.dark, self.dark_job) = (vec![], None);
            return self.arm_skip();
        }
        if self.dark_job.is_some() || self.kind != Kind::Video || !self.has_video || self.anim || !ff::available() {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        let job = DarkJob::default();
        let (id, d, j) = (self.id, self.duration(), job.0.clone());
        self.dark_job = Some(job);
        self.spawn(move || Msg::Dark { id, list: crate::dark::find(&p, d, &j) });
    }

    /// Мы внутри чёрного участка: перескакиваем в его конец.
    pub(super) fn check_dark(&mut self) {
        let t = self.pos();
        if !self.playing || self.ab_in {
            return;
        }
        if let Some((_, to)) = self.dark.iter().find(|(a, b)| t >= *a && t < b - 0.7).copied() {
            self.jump(to);
            self.say(tr("dark_done"));
        }
    }
}

/// Поиск, который прервётся, когда станет не нужен.
#[derive(Default)]
pub struct DarkJob(pub ff::Job);
impl Drop for DarkJob {
    fn drop(&mut self) {
        self.0.stop();
    }
}
