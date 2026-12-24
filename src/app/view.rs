//! Масштаб и поворот фото.

use super::*;

impl App {
    pub fn shown_size(&self) -> (f32, f32) {
        let Some(p) = &self.photo else { return (1.0, 1.0) };
        let swap = (p.orient >= 5) != (self.turns % 2 == 1);
        if swap { (p.size.1, p.size.0) } else { p.size }
    }

    pub(super) fn fit_view(&self) -> View {
        let (w, h) = self.shown_size();
        let k = (self.g.w as f32 / w).min(self.g.h as f32 / h).min(1.0);
        View { k, x: 0.0, y: 0.0 }
    }

    pub(super) fn clamp_view(&self, mut v: View) -> View {
        let (w, h) = self.shown_size();
        let mx = ((w * v.k - self.g.w as f32) / 2.0).max(0.0);
        let my = ((h * v.k - self.g.h as f32) / 2.0).max(0.0);
        v.x = v.x.clamp(-mx, mx);
        v.y = v.y.clamp(-my, my);
        v
    }

    pub(super) fn zoom(&mut self, factor: f32, at: Option<(f32, f32)>) {
        if self.photo.is_some() {
            let k = (self.target.k * factor).clamp(self.fit_view().k, 40.0);
            self.zoom_to(k, at);
        }
    }

    /// Приближает видео; под точкой at картинка остаётся на месте.
    pub(super) fn magnify(&mut self, factor: f32, at: Option<(f32, f32)>) {
        if self.kind != Kind::Video || !self.has_video || self.anim {
            return;
        }
        let k = (self.lens.k * factor).clamp(1.0, 8.0);
        let k = if k < 1.02 { 1.0 } else { k };
        let (cx, cy) = at.map_or((0.0, 0.0), |(x, y)| (x - self.g.w as f32 / 2.0, y - self.g.h as f32 / 2.0));
        let r = k / self.lens.k;
        self.lens = View { k, x: cx - (cx - self.lens.x) * r, y: cy - (cy - self.lens.y) * r };
        self.settle();
        self.say(&format!("{:.0} %", k * 100.0));
        self.poke();
    }

    /// Сдвигает приближённое видео вслед за мышью.
    pub(super) fn shift_lens(&mut self, dx: f32, dy: f32) {
        (self.lens.x, self.lens.y) = (self.lens.x + dx, self.lens.y + dy);
        self.settle();
    }

    /// Возвращает сдвиг в пределы: иначе мышь тянула бы пустоту.
    fn settle(&mut self) {
        let k = self.lens.k;
        if k <= 1.0 {
            self.lens = LENS;
        } else {
            let (w, h) = (self.g.w as f32 * (k - 1.0) / 2.0, self.g.h as f32 * (k - 1.0) / 2.0);
            (self.lens.x, self.lens.y) = (self.lens.x.clamp(-w, w), self.lens.y.clamp(-h, h));
        }
        self.layout_video();
        self.dirty = true;
    }

    pub(super) fn zoom_to(&mut self, k: f32, at: Option<(f32, f32)>) {
        let t = self.target;
        let (cx, cy) = at.map_or((0.0, 0.0), |(x, y)| (x - self.g.w as f32 / 2.0, y - self.g.h as f32 / 2.0));
        let r = k / t.k;
        self.target = self.clamp_view(View { k, x: cx - (cx - t.x) * r, y: cy - (cy - t.y) * r });
        self.fit = k <= self.fit_view().k * 1.001;
        self.need_full();
        self.poke();
    }

    /// Фото хранится в размере окна; крупнее читаем, только когда этого уже не хватает.
    pub(super) fn need_full(&mut self) {
        if let Some(p) = &self.photo
            && !p.full
            && !self.loading_full
            && p.size.0 * self.target.k > unsafe { p.bmp.GetPixelSize() }.width as f32 + 2.0
        {
            let fit = if self.fit { self.photo_box() } else { image::FULL };
            self.loading_full = true;
            self.request(p.path.clone(), fit);
        } else if self.oversized() {
            // Вернулись к обычному виду: если не приблизят снова, оригинал отпустим.
            unsafe { SetTimer(Some(self.hwnd), T_REST, 3000, None) };
        }
    }

    /// Окно со стороны неповёрнутого фото.
    pub(super) fn photo_box(&self) -> (u32, u32) {
        let (w, h) = (self.g.w, self.g.h);
        if self.turns % 2 == 0 { (w, h) } else { (h, w) }
    }

    /// В памяти оригинал больше 32 МБ, а показан он целиком в окне.
    pub(super) fn oversized(&self) -> bool {
        self.fit
            && !self.loading_full
            && self.photo.as_ref().is_some_and(|p| {
                let s = unsafe { p.bmp.GetPixelSize() };
                p.gif.is_none() && !is_svg(&p.path) && s.width as u64 * s.height as u64 > 8 << 20 && p.size.0 * self.target.k < s.width as f32 * 0.7
            })
    }

    /// Буферы интерфейса освободим, если он долго не понадобится.
    pub fn free_later(&self) {
        unsafe { SetTimer(Some(self.hwnd), T_FREE, 15000, None) };
    }

    pub(super) fn rotate(&mut self) {
        self.turns = (self.turns + 1) % 4;
        self.turned();
    }

    pub(super) fn mirror(&mut self) {
        // Отражаем то, что видно, а поворот считается после отражения.
        self.mirrored = !self.mirrored;
        self.turns = (4 - self.turns) % 4;
        self.turned();
    }

    /// Показывает картинку с новым поворотом.
    pub(super) fn turned(&mut self) {
        self.layout_video();
        self.dirty = true;
        if self.photo.is_some() {
            self.fit = true;
            self.view = self.fit_view();
            self.target = self.view;
            self.need_full();
            self.poke();
        }
    }

    pub(super) fn toggle_fit(&mut self, at: Option<(f32, f32)>) {
        if self.fit {
            self.zoom_to(if self.target.k < 1.0 { 1.0 } else { 2.0 }, at)
        } else {
            self.zoom_to(self.fit_view().k, None)
        }
    }
}
