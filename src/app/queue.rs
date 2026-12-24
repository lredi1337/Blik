//! Очередь: сортировка, перемешивание, поиск, возвращение прежней.

use super::*;

/// Случайный порядок (Фишер и Йетс); k: случайное число на каждый шаг.
fn mix<T>(v: &mut [T], mut k: impl FnMut() -> u64) {
    for i in (1..v.len()).rev() {
        v.swap(i, (k() % (i as u64 + 1)) as usize);
    }
}

impl App {
    /// По именам, как в Проводнике.
    pub(super) fn sort_list(&mut self) {
        files::sort(&mut self.list);
        self.reordered("sorted");
    }

    /// Перемешивает; играющий файл становится первым, чтобы прозвучали все.
    pub(super) fn mix_list(&mut self) {
        use std::hash::{BuildHasher, Hasher};
        let seed = std::collections::hash_map::RandomState::new();
        let mut n = 0;
        mix(&mut self.list, || {
            n += 1;
            let mut h = seed.build_hasher();
            h.write_u64(n);
            h.finish()
        });
        if let Some(k) = self.list.iter().position(|p| Some(p) == self.path.as_ref()) {
            self.list.swap(0, k);
        }
        self.reordered("mixed");
    }

    fn reordered(&mut self, said: &'static str) {
        self.own_list = true;
        let at = self.list.iter().position(|p| Some(p) == self.path.as_ref()).unwrap_or(0) + 1;
        let fit = self.rows_fit();
        self.scroll = at.saturating_sub(fit / 2).min((self.list.len() + 1).saturating_sub(fit));
        self.say(tr(said));
        self.dirty = true;
    }

    /// Файлы очереди, в имени которых есть все набранные слова.
    pub(super) fn search_list(&mut self) {
        let words: Vec<String> = self.find.to_lowercase().split_whitespace().map(str::to_string).collect();
        let fits = |p: &PathBuf| {
            let n = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
            words.iter().all(|w| n.contains(w.as_str()))
        };
        self.hits = self.list.iter().enumerate().filter(|(_, p)| fits(p)).map(|(i, _)| i as u32).collect();
        self.scroll = 0;
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.dirty = true;
    }

    pub(super) fn open_search(&mut self) {
        self.find.clear();
        self.show_page(Page::Files);
        self.search_list();
    }

    /// Запоминает собранную очередь, чтобы потом вернуть.
    pub(super) fn keep_queue(&mut self) {
        if self.own_list && self.list.len() > 1 && self.opts[set::RECENT] == 1 {
            files::keep_queue(&self.list, self.path.as_deref());
        }
    }

    pub(super) fn restore_queue(&mut self) {
        let Some((v, at)) = files::kept_queue() else { return self.say(tr("queue_none")) };
        self.menu = false;
        self.keep_queue();
        let n = v.len();
        let first = v[at].clone();
        (self.list, self.own_list) = (v, true);
        self.open(&first);
        self.say(&trf("queued", &[&n]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mixes() {
        let mut v: Vec<u32> = (0..100).collect();
        let mut n = 7u64;
        mix(&mut v, || {
            n = n.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            n >> 33
        });
        assert_ne!(v, (0..100).collect::<Vec<_>>());
        v.sort();
        assert_eq!(v, (0..100).collect::<Vec<_>>());
        mix(&mut v[..0], || 0);
    }
}
