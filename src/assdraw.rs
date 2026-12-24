//! Рисует субтитры ASS: раскладывает текст, превращает буквы в контуры и держит готовое,
//! пока реплика на экране.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::core::*;
use windows_numerics::{Matrix3x2, Vector2};

use crate::ass::{Color, Doc, Line, Look, Mask, Point, Seg, Sing, Step, Way, drawing};
use crate::gfx::R;

/// Куда рисовать, в единицах окна.
#[derive(Clone, PartialEq)]
pub struct View {
    /// Весь кадр видео: к нему привязаны надписи с координатами.
    pub video: R,
    /// Видимая часть кадра: в ней держатся обычные реплики.
    pub area: R,
    /// Размер обычных реплик из настроек.
    pub zoom: f32,
    /// Тёмная подложка под обычными репликами.
    pub back: bool,
    /// Во сколько раз кадр на экране больше, чем в файле.
    pub pixel: f32,
}

/// Подобранный шрифт.
#[derive(Clone)]
struct Font {
    set: Option<IDWriteFontCollection>,
    family: HSTRING,
    weight: DWRITE_FONT_WEIGHT,
    style: DWRITE_FONT_STYLE,
    stretch: DWRITE_FONT_STRETCH,
    /// Размер в ASS это высота строки: отсюда кегль и доля над базовой линией.
    em: f32,
    up: f32,
}

struct Part {
    shape: ID2D1Geometry,
    /// Границы вместе с обводкой.
    area: D2D_RECT_F,
    fill: Color,
    second: Color,
    edge: Color,
    shade: Color,
    border: Point,
    /// Готовая обводка, если по ширине и высоте она разная.
    line: Option<ID2D1Geometry>,
    shadow: Point,
    turn: [f32; 3],
    /// Размытие краёв, в точках экрана.
    blur: f32,
    /// Кусок реплики, к которому относится.
    seg: usize,
    sing: Option<Sing>,
}

struct Block {
    w: f32,
    h: f32,
    /// Обводка и тень выходят за высоту строк сверху и снизу.
    pad: (f32, f32),
    parts: Vec<Part>,
}

/// То же, но в перспективе: контур и обводка уже пересчитаны.
struct Bent {
    shape: ID2D1Geometry,
    edge: Option<ID2D1Geometry>,
}

impl Block {
    fn new(w: f32, h: f32, parts: Vec<Part>) -> Block {
        let max = |f: fn(&Part) -> f32| parts.iter().map(f).fold(0.0, f32::max);
        Block { w, h, pad: (max(|p| p.border[1]), max(|p| p.border[1] + p.shadow[1].max(0.0))), parts }
    }
}

struct Item {
    event: usize,
    line: Line,
    block: Block,
    /// Верх обычной реплики; назначается один раз, чтобы текст не прыгал.
    top: Option<f32>,
    pos: Option<Point>,
    alpha: f32,
    /// Время от начала реплики и сколько спето.
    now: f32,
    sung: f32,
}

pub struct Painter {
    dw: IDWriteFactory5,
    d2: ID2D1Factory,
    round: ID2D1StrokeStyle,
    /// Шрифты из файла, затем системные.
    sets: Vec<(IDWriteFontSet, Option<IDWriteFontCollection>)>,
    faces: HashMap<(Arc<str>, bool, bool), Font>,
    items: Vec<Item>,
    view: Option<View>,
}

const SEMI: f32 = 0.995;
/// Больше реплик одновременно не рисуем.
const MOST: usize = 400;

impl Painter {
    pub fn new(dw: &IDWriteFactory, dc: &ID2D1DeviceContext) -> Result<Painter> {
        unsafe {
            let dw: IDWriteFactory5 = dw.cast()?;
            let d2 = dc.GetFactory()?;
            let round = d2.CreateStrokeStyle(&D2D1_STROKE_STYLE_PROPERTIES { lineJoin: D2D1_LINE_JOIN_ROUND, miterLimit: 1.0, ..Default::default() }, None)?;
            let sets = vec![(dw.GetSystemFontSet()?, None)];
            Ok(Painter { dw, d2, round, sets, faces: HashMap::new(), items: vec![], view: None })
        }
    }

    /// Добавляет шрифты, вложенные в видео.
    pub fn add_fonts(&mut self, files: &[PathBuf]) {
        let r: Result<()> = (|| unsafe {
            let b = self.dw.CreateFontSetBuilder()?;
            for f in files {
                // Испорченный шрифт просто пропускаем.
                if let Ok(f) = self.dw.CreateFontFileReference(&HSTRING::from(f.as_path()), None) {
                    let _ = b.AddFontFile(&f);
                }
            }
            let set = b.CreateFontSet()?;
            let all = self.dw.CreateFontCollectionFromFontSet(&set)?;
            self.sets.insert(0, (set, Some(all.cast()?)));
            Ok(())
        })();
        if r.is_ok() {
            self.faces.clear();
            self.items.clear();
        }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Готовит реплики к моменту t; true, если картинка изменилась.
    pub fn update(&mut self, doc: &Doc, t: f64, view: View) -> bool {
        let mut new = false;
        if self.view.as_ref() != Some(&view) {
            new = !self.items.is_empty();
            self.items.clear();
        }
        let mut on = doc.active(t);
        // Верхние слои важнее, остальное в таком количестве всё равно не прочесть.
        on.drain(..on.len().saturating_sub(MOST));
        let mut old = std::mem::take(&mut self.items);
        new |= old.len() != on.len();
        for event in on {
            let e = &doc.events[event];
            let (ms, len) = (((t - e.start) * 1000.0) as f32, ((e.end - e.start) * 1000.0) as f32);
            let it = match old.iter().position(|o| o.event == event) {
                Some(i) => {
                    let mut it = old.swap_remove(i);
                    if it.line.live {
                        let line = doc.line(event, t);
                        if line != it.line {
                            it.block = self.build(doc, &line, e.margin, &view);
                            it.line = line;
                            new = true;
                        }
                    }
                    it
                }
                None => {
                    new = true;
                    let line = doc.line(event, t);
                    let block = self.build(doc, &line, e.margin, &view);
                    Item { event, line, block, top: None, pos: None, alpha: 1.0, now: 0.0, sung: 0.0 }
                }
            };
            self.items.push(it);
            let it = self.items.last_mut().unwrap();
            let (pos, alpha) = it.line.at(ms, len);
            new |= pos != it.pos || alpha != it.alpha;
            let sung = it.line.sung(ms);
            new |= sung != it.sung;
            (it.pos, it.alpha, it.now, it.sung) = (pos, alpha, ms, sung);
        }
        self.place(doc, &view);
        self.view = Some(view);
        new
    }

    /// Раскладывает обычные реплики, чтобы они не накрывали друг друга.
    fn place(&mut self, doc: &Doc, v: &View) {
        for i in 0..self.items.len() {
            let it = &self.items[i];
            if it.top.is_some() || it.pos.is_some() {
                continue;
            }
            let (e, row, h, (up, down)) = (&doc.events[it.event], (it.line.align - 1) / 3, it.block.h, it.block.pad);
            let m = e.margin[2] * v.video.h / doc.size[1];
            let mut y = match row {
                0 => v.area.y + v.area.h - m - h,
                1 => v.area.y + (v.area.h - h) / 2.0,
                _ => v.area.y + m,
            };
            // Снизу отступаем вверх, сверху и посередине вниз.
            loop {
                let hit = self.items.iter().filter(|o| doc.events[o.event].layer == e.layer).find_map(|o| {
                    let top = o.top? - o.block.pad.0;
                    let end = top + o.block.pad.0 + o.block.h + o.block.pad.1;
                    (h > 0.0 && o.block.h > 0.0 && y - up < end - 0.5 && top < y + h + down - 0.5).then_some((top, end))
                });
                match hit {
                    Some((top, _)) if row == 0 => y = top - h - down,
                    Some((_, end)) => y = end + up,
                    None => break,
                }
            }
            self.items[i].top = Some(y);
        }
    }

    /// Нижний край обычных реплик внизу кадра: чтобы поднять их над панелью.
    pub fn bottom(&self) -> f32 {
        let low = self.items.iter().filter(|i| i.line.align <= 3 && i.block.h > 0.0);
        low.filter_map(|i| Some(i.top? + i.block.h)).fold(0.0, f32::max)
    }

    pub fn draw(&self, doc: &Doc, dc: &ID2D1DeviceContext, brush: &ID2D1SolidColorBrush, lift: f32) {
        let Some(v) = &self.view else { return };
        let (kx, ky) = (v.video.w / doc.size[0], v.video.h / doc.size[1]);
        for it in &self.items {
            if it.alpha <= 0.0 || it.block.parts.is_empty() {
                continue;
            }
            let (b, a) = (&it.block, it.line.align - 1);
            let (ax, ay) = ((a % 3) as f32 / 2.0, 1.0 - (a / 3) as f32 / 2.0);
            // Точка привязки на экране.
            let (px, py) = match (it.pos, it.top) {
                (Some([x, y]), _) => (v.video.x + x * kx, v.video.y + y * ky),
                (None, top) => {
                    let [l, r, _] = doc.events[it.event].margin;
                    let (x, w) = (v.area.x + l * kx, v.area.w - (l + r) * kx);
                    (x + w * ax, top.unwrap_or(0.0) + b.h * ay - if a < 3 { lift } else { 0.0 })
                }
            };
            let (ox, oy) = it.line.origin.map_or((px, py), |[x, y]| (v.video.x + x * kx, v.video.y + y * ky));
            let (dx, dy) = (px - b.w * ax, py - b.h * ay);
            let deep = |i: usize| b.parts[i].turn[0] != 0.0 || b.parts[i].turn[1] != 0.0;
            // Наклон в глубину: контуры считаем сами, с перспективой, как libass.
            let mut bend: Vec<Option<Bent>> = vec![];
            for (i, p) in b.parts.iter().enumerate() {
                if !deep(i) {
                    bend.push(None);
                    continue;
                }
                let ([sx, sy, sz], [cx, cy, cz]) = (p.turn.map(f32::sin), p.turn.map(f32::cos));
                let far = 312.5 * ky;
                let turn = move |p: Vector2| {
                    let (x, y) = (p.x + dx - ox, p.y + dy - oy);
                    let (x, y) = (x * cz + y * sz, y * cz - x * sz);
                    let (y, z) = (y * cx, -y * sx);
                    let (x, z) = (x * cy - z * sy, x * sy + z * cy);
                    let k = far / (z.max(far * 0.05 - far) + far);
                    Vector2 { x: x * k + ox, y: y * k + oy }
                };
                bend.push(self.lean(p, turn).ok());
            }
            // Поворот у каждого куска свой, а точка вращения общая.
            let base = |i: usize| match &bend[i] {
                Some(_) => Matrix3x2::identity(),
                None => {
                    let (sz, cz) = b.parts[i].turn[2].sin_cos();
                    let spin = Matrix3x2 { m11: cz, m12: -sz, m21: sz, m22: cz, m31: 0.0, m32: 0.0 };
                    Matrix3x2::translation(dx - ox, dy - oy) * spin * Matrix3x2::translation(ox, oy)
                }
            };
            let shape = |i: usize| bend[i].as_ref().map_or(&b.parts[i].shape, |s| &s.shape);
            unsafe {
                let set = |i: usize, [x, y]: Point| dc.SetTransform(&(base(i) * Matrix3x2::translation(x, y)));
                let paint = |c: Color, a: f32| brush.SetColor(&D2D1_COLOR_F { r: c[0], g: c[1], b: c[2], a });
                let stroke = |i: usize| match (&bend[i], &b.parts[i].line) {
                    (Some(Bent { edge: Some(e), .. }), _) | (None, Some(e)) => dc.FillGeometry(e, brush, None),
                    (Some(_), _) => {}
                    (None, None) => dc.DrawGeometry(&b.parts[i].shape, brush, b.parts[i].border[0] * 2.0, &self.round),
                };
                let fill = |i: usize| dc.FillGeometry(shape(i), brush, None);
                // Слой: внутри рисуем как обычно, а прозрачность применяется к готовому целому.
                let layer = |i: usize, opacity: f32| {
                    let area = if deep(i) { D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 } } else { b.parts[i].area };
                    let q = D2D1_LAYER_PARAMETERS1 { contentBounds: area, maskTransform: Matrix3x2::identity(), opacity, ..Default::default() };
                    dc.PushLayer(&q, None);
                };
                // Обводка слога, до которого очередь не дошла, при \ko не видна.
                let waits = |p: &Part| p.sing.is_some_and(|s| s.how == Way::Edge && s.done(it.now) < 1.0);
                let lined = |p: &Part| p.border != [0.0; 2] && p.edge[3] > 0.0 && !waits(p);
                // Сквозь полупрозрачные буквы обводка просвечивать не должна.
                let glass = |p: &Part| lined(p) && p.fill[3] * it.alpha < SEMI;
                let shades = |blur: f32| {
                    for (i, p) in b.parts.iter().enumerate().filter(|(_, p)| p.blur == blur && p.shadow != [0.0; 2] && p.shade[3] > 0.0) {
                        set(i, p.shadow);
                        let a = p.shade[3] * it.alpha;
                        // Полупрозрачные буквы и обводка вместе дали бы тёмный шов.
                        let whole = p.border != [0.0; 2] && a < SEMI;
                        if whole {
                            layer(i, a);
                        }
                        paint(p.shade, if whole { 1.0 } else { a });
                        if p.border != [0.0; 2] {
                            stroke(i);
                        }
                        fill(i);
                        if whole {
                            dc.PopLayer();
                        }
                    }
                };
                let letters = |i: usize, p: &Part, alpha: f32| {
                    set(i, [0.0; 2]);
                    let Some(s) = p.sing else {
                        paint(p.fill, p.fill[3] * alpha);
                        return fill(i);
                    };
                    match (s.how, s.done(it.now)) {
                        (Way::Sweep, k) if k > 0.0 && k < 1.0 && !deep(i) => {
                            // Граница едет по всему слогу, даже если он из нескольких кусков.
                            let own = b.parts.iter().filter(|q| q.seg == p.seg);
                            let (l, r) = own.fold((f32::MAX, f32::MIN), |a, q| (a.0.min(q.area.left), a.1.max(q.area.right)));
                            let x = l + (r - l) * k;
                            for (c, l, r) in [(p.fill, p.area.left, x), (p.second, x, p.area.right)] {
                                if r > l {
                                    dc.PushAxisAlignedClip(&D2D_RECT_F { left: l, right: r, ..p.area }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                                    paint(c, c[3] * alpha);
                                    fill(i);
                                    dc.PopAxisAlignedClip();
                                }
                            }
                        }
                        (_, k) => {
                            let c = if k > 0.0 { p.fill } else { p.second };
                            paint(c, c[3] * alpha);
                            fill(i);
                        }
                    }
                };
                let edges = |own: bool, blur: f32| {
                    for (i, p) in b.parts.iter().enumerate().filter(|(_, p)| p.blur == blur && lined(p)) {
                        set(i, [0.0; 2]);
                        if glass(p) {
                            layer(i, it.alpha);
                            paint(p.edge, p.edge[3]);
                            stroke(i);
                            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
                            if own {
                                letters(i, p, 1.0);
                            } else {
                                paint(p.fill, 0.0);
                                fill(i);
                            }
                            dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
                            dc.PopLayer();
                        } else {
                            paint(p.edge, p.edge[3] * it.alpha);
                            stroke(i);
                        }
                    }
                };
                // Размывается обводка, а если её нет, то сами буквы.
                let soft = |p: &Part| p.blur > 0.0 && !lined(p);
                let mut kinds: Vec<f32> = b.parts.iter().map(|p| p.blur).filter(|b| *b > 0.0).collect();
                kinds.sort_by(f32::total_cmp);
                kinds.dedup();
                let hazes: Vec<_> = kinds.into_iter().filter_map(|blur| {
                    self.haze(dc, blur, || {
                        shades(blur);
                        edges(false, blur);
                        b.parts.iter().enumerate().filter(|(_, p)| p.blur == blur && soft(p)).for_each(|(i, p)| letters(i, p, it.alpha));
                    })
                }).collect();

                let place = |[x, y]: Point| Vector2 { x: v.video.x + x * kx, y: v.video.y + y * ky };
                let mask = match (&it.line.mask, it.line.clip) {
                    (Some(Mask { draw, path }), _) => {
                        outline(&self.d2, &drawing(path), |[x, y]| place([x * draw, y * draw]), it.line.hole.then_some(v.video)).ok()
                    }
                    (None, Some([x1, y1, x2, y2])) if it.line.hole => {
                        let path = [Step::Move([x1, y1]), Step::Line([x2, y1]), Step::Line([x2, y2]), Step::Line([x1, y2])];
                        outline(&self.d2, &path, place, Some(v.video)).ok()
                    }
                    _ => None,
                };
                let clip = it.line.clip.filter(|_| !it.line.hole);
                dc.SetTransform(&Matrix3x2::identity());
                if let Some(m) = &mask {
                    let all = D2D_RECT_F { left: -1e6, top: -1e6, right: 1e6, bottom: 1e6 };
                    let q = D2D1_LAYER_PARAMETERS1 {
                        contentBounds: all,
                        geometricMask: std::mem::ManuallyDrop::new(Some(m.clone())),
                        maskTransform: Matrix3x2::identity(),
                        opacity: 1.0,
                        ..Default::default()
                    };
                    dc.PushLayer(&q, None);
                    drop(std::mem::ManuallyDrop::into_inner(q.geometricMask));
                } else if let Some([x1, y1, x2, y2]) = clip {
                    let (a, b) = (place([x1.min(x2), y1.min(y2)]), place([x1.max(x2), y1.max(y2)]));
                    dc.PushAxisAlignedClip(&D2D_RECT_F { left: a.x, top: a.y, right: b.x, bottom: b.y }, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                }
                for e in &hazes {
                    dc.DrawImage(e, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
                }
                shades(0.0);
                edges(true, 0.0);
                let done = |p: &Part| if p.blur > 0.0 { soft(p) } else { glass(p) };
                b.parts.iter().enumerate().filter(|(_, p)| !done(p)).for_each(|(i, p)| letters(i, p, it.alpha));
                dc.SetTransform(&Matrix3x2::identity());
                if mask.is_some() {
                    dc.PopLayer();
                } else if clip.is_some() {
                    dc.PopAxisAlignedClip();
                }
            }
        }
        unsafe { dc.SetTransform(&Matrix3x2::identity()) };
    }

    /// Контур и обводка куска, пересчитанные точка за точкой.
    fn lean(&self, p: &Part, f: impl Fn(Vector2) -> Vector2 + Copy + Send + Sync + 'static) -> Result<Bent> {
        let edge = match &p.line {
            Some(l) => Some(bent(&self.d2, l, f)?),
            None if p.border[0] > 0.0 => Some(bent(&self.d2, &self.around(&p.shape, p.border[0], 0.1)?, f)?),
            None => None,
        };
        Ok(Bent { shape: bent(&self.d2, &p.shape, f)?, edge })
    }

    /// Обводка как отдельный контур.
    fn around(&self, g: &ID2D1Geometry, border: f32, fine: f32) -> Result<ID2D1Geometry> {
        unsafe {
            let out = self.d2.CreatePathGeometry()?;
            let sink = out.Open()?;
            g.Widen(border * 2.0, &self.round, None, fine, &sink)?;
            sink.Close()?;
            out.cast()
        }
    }

    /// Размывает то, что нарисует `f`.
    fn haze(&self, dc: &ID2D1DeviceContext, blur: f32, f: impl Fn()) -> Option<ID2D1Image> {
        unsafe {
            let list = dc.CreateCommandList().ok()?;
            let old = dc.GetTarget().ok()?;
            dc.SetTarget(&list);
            f();
            dc.SetTransform(&Matrix3x2::identity());
            dc.SetTarget(&old);
            list.Close().ok()?;
            let e = dc.CreateEffect(&CLSID_D2D1GaussianBlur).ok()?;
            e.SetInput(0, &list, true);
            e.SetValue(D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, D2D1_PROPERTY_TYPE_FLOAT, &blur.to_ne_bytes()).ok()?;
            e.GetOutput().ok()
        }
    }

    fn build(&mut self, doc: &Doc, l: &Line, margin: [f32; 3], v: &View) -> Block {
        self.try_build(doc, l, margin, v).unwrap_or_else(|_| Block::new(0.0, 0.0, vec![]))
    }

    fn try_build(&mut self, doc: &Doc, l: &Line, margin: [f32; 3], v: &View) -> Result<Block> {
        let (kx, mut ky) = (v.video.w / doc.size[0], v.video.h / doc.size[1]);
        // Один рисунок и больше ничего: самый частый случай. Рисунок среди текста раскладываем как букву.
        if let [s] = &l.segs.iter().filter(|s| !s.text.trim().is_empty()).collect::<Vec<_>>()[..]
            && s.draw > 0.0
        {
            return self.drawn(doc, s, kx, ky, v.pixel);
        }
        let plain = l.at(0.0, 1.0).0.is_none();
        if plain {
            ky *= v.zoom;
        }
        let (mut text, mut ranges) = (vec![], vec![]);
        // Пробелы в начале строки не видны, как в эталоне.
        let mut fresh = true;
        // Каждый кусок арабской строки встаёт справа от прежнего: так рисуют VSFilter и libass,
        // и авторы переводов на это рассчитывают. Невидимый знак U+200E разделяет куски.
        let split = l.segs.len() > 1 && l.segs.iter().any(|s| s.text.chars().any(backwards));
        for s in &l.segs {
            let from = text.len() as u32;
            if split && from > 0 {
                text.push(0x200E);
            }
            if s.draw > 0.0 {
                text.push(0xFFFC);
                fresh = false;
            } else {
                for c in s.text.chars() {
                    if !(fresh && c == ' ') {
                        text.extend_from_slice(c.encode_utf16(&mut [0; 2]));
                        fresh = c == '\n';
                    }
                }
            }
            ranges.push(DWRITE_TEXT_RANGE { startPosition: from, length: text.len() as u32 - from });
        }
        let first = match l.segs.first() {
            Some(s) if !text.is_empty() => &s.look,
            _ => return Ok(Block::new(0.0, 0.0, vec![])),
        };
        // Разный масштаб по осям получаем растяжением готовых контуров.
        let wide = |k: &Look| if k.sy > 0.0 { (k.sx / k.sy).clamp(0.01, 100.0) } else { 1.0 };
        let rx = wide(first);
        let room = ((v.area.w - (margin[0] + margin[1]) * kx) / rx).max(1.0);
        unsafe {
            let f = self.dw.CreateTextFormat(w!("Segoe UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 20.0, &crate::lang::locale())?;
            f.SetTextAlignment(match (l.align - 1) % 3 {
                0 => DWRITE_TEXT_ALIGNMENT_LEADING,
                1 => DWRITE_TEXT_ALIGNMENT_CENTER,
                _ => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            let t = self.dw.CreateTextLayout(&text, &f, room, 1e5)?;
            let t1: IDWriteTextLayout1 = t.cast()?;
            let (mut heights, mut marks, mut arts) = (vec![], vec![], vec![]);
            let plainly = self.dw.CreateTypography()?;
            plainly.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_KERNING, parameter: 0 })?;
            for (s, &r) in l.segs.iter().zip(&ranges) {
                let k = &s.look;
                // Метка делит текст на куски и говорит, к какому виду кусок относится.
                let m: IUnknown = self.d2.CreatePathGeometry()?.cast()?;
                t.SetDrawingEffect(&m, r)?;
                marks.push(m);
                if s.draw > 0.0 {
                    let (g, w, h) = self.art(s, kx, ky)?;
                    let low = s.low * s.draw * k.sy * ky;
                    heights.push((h - low, low));
                    t.SetInlineObject(&IDWriteInlineObject::from(Art { w: w / rx, h }), r)?;
                    let up = Matrix3x2 { m11: 1.0 / rx, m12: 0.0, m21: 0.0, m22: 1.0, m31: 0.0, m32: low - h };
                    arts.push(Some(self.d2.CreateTransformedGeometry(&g, &up)?.cast::<ID2D1Geometry>()?));
                    continue;
                }
                arts.push(None);
                if !doc.kern {
                    t1.SetPairKerning(false, r)?;
                    t.SetTypography(&plainly, r)?;
                }
                let font = self.font(k);
                let size = (k.size * k.sy * ky).clamp(0.1, 5000.0);
                heights.push((size * font.up, size * (1.0 - font.up)));
                if let Some(c) = &font.set {
                    t.SetFontCollection(c, r)?;
                }
                t.SetFontFamilyName(&font.family, r)?;
                t.SetFontWeight(font.weight, r)?;
                t.SetFontStyle(font.style, r)?;
                t.SetFontStretch(font.stretch, r)?;
                t.SetFontSize(size * font.em, r)?;
                t.SetUnderline(k.underline, r)?;
                t.SetStrikethrough(k.strike, r)?;
                if k.spacing != 0.0 {
                    t1.SetCharacterSpacing(0.0, k.spacing * k.sy * ky, 0.0, r)?;
                }
            }
            if text.iter().any(|c| *c >= 0x590 && !matches!(c, 0x2000..=0x206F | 0xFFFC)) {
                self.level(&t, &ranges, &l.segs, ky)?;
            }
            let count = || {
                let mut n = 0;
                let _ = t.GetLineMetrics(None, &mut n);
                n as usize
            };
            if l.wrap == 2 {
                t.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            } else if l.wrap != 1 {
                // Строки примерно равной длины: самая узкая ширина с тем же числом строк.
                let n = count();
                if n > 1 {
                    let (mut lo, mut hi) = (room / n as f32 / 2.0, room);
                    for _ in 0..9 {
                        let mid = (lo + hi) / 2.0;
                        t.SetMaxWidth(mid)?;
                        if count() > n { lo = mid } else { hi = mid }
                    }
                    t.SetMaxWidth(hi)?;
                }
            }
            let mut lines = vec![DWRITE_LINE_METRICS::default(); count()];
            let mut n = 0;
            t.GetLineMetrics(Some(&mut lines), &mut n)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            t.GetMetrics(&mut m)?;

            // Высоту строк считаем сами: у DirectWrite она другая.
            let (mut rows, mut from, mut their, mut y) = (vec![], 0, 0.0, 0.0);
            for q in &lines {
                let to = from + q.length - q.newlineLength;
                let inside = ranges.iter().zip(&heights).filter(|(r, _)| from < to && r.startPosition < to && from < r.startPosition + r.length);
                let (mut up, mut down) = inside.fold((0.0f32, 0.0f32), |a, (_, h)| (a.0.max(h.0), a.1.max(h.1)));
                if up + down == 0.0 {
                    let at = ranges.iter().rposition(|r| r.startPosition <= from).unwrap_or(0);
                    (up, down) = (heights[at].0 / 2.0, heights[at].1 / 2.0);
                }
                their += q.height;
                rows.push((their, y + up, up, from, y + up + down));
                y += up + down;
                from += q.length;
            }

            // Шрифт с «@» в имени: иероглифы лежат на боку, чтобы повёрнутая строка читалась сверху вниз.
            let lying = l.segs.iter().zip(&marks).filter(|(s, _)| s.draw <= 0.0 && s.look.font.starts_with('@')).map(|(_, m)| m.as_raw() as usize).collect();
            let pen = ComObject::new(Pen { d2: self.d2.clone(), out: Mutex::new(vec![]), faces: None, lying });
            t.Draw(None, &pen.to_interface::<IDWriteTextRenderer>(), 0.0, 0.0)?;
            let (mut parts, mut plate) = (vec![], None);
            let pieces = std::mem::take(&mut *pen.out.lock().unwrap());
            let cover = plain && v.back;
            if (first.boxed || cover) && !pieces.is_empty() {
                let pad = if first.boxed { self.thick(doc, first.border[0], ky, v.pixel) } else { y / rows.len() as f32 * 0.14 };
                let r = D2D_RECT_F { left: -pad, top: -pad, right: m.width * rx + pad, bottom: y + pad };
                let color = if first.boxed { first.edge } else { [0.0, 0.0, 0.0, 0.65] };
                let shape = if first.boxed {
                    // У каждой строки плашка своей ширины.
                    let mut steps = vec![];
                    for (q, r) in lines.iter().zip(&rows).filter(|(q, _)| q.length > q.newlineLength) {
                        let mut hits = [DWRITE_HIT_TEST_METRICS::default(); 32];
                        let mut n = 0;
                        let _ = t.HitTestTextRange(r.3, q.length - q.trailingWhitespaceLength, 0.0, 0.0, Some(&mut hits), &mut n);
                        let (a, b) = hits[..(n as usize).min(32)].iter().fold((f32::MAX, f32::MIN), |e, h| (e.0.min(h.left), e.1.max(h.left + h.width)));
                        if a < b {
                            let (a, b, c, d) = ((a - m.left) * rx - pad, (b - m.left) * rx + pad, r.1 - r.2 - pad, r.4 + pad);
                            steps.extend([Step::Move([a, c]), Step::Line([b, c]), Step::Line([b, d]), Step::Line([a, d])]);
                        }
                    }
                    outline(&self.d2, &steps, |[x, y]| Vector2 { x, y }, None)?
                } else {
                    self.d2.CreateRectangleGeometry(&r)?.cast()?
                };
                plate = Some(Part { shape, area: r, fill: color, second: color, edge: color, shade: first.shade, border: [0.0; 2], line: None, turn: first.turn.map(f32::to_radians), blur: self.blur(first, ky), shadow: if first.boxed { first.shadow.map(|v| v * ky) } else { [0.0; 2] }, seg: 0, sing: None });
            }
            // Каждая строка наклоняется вверх от своего начала.
            let line_of = |y: f32| rows.iter().position(|r| y < r.0).unwrap_or(rows.len().saturating_sub(1));
            let mut starts = vec![f32::MAX; rows.len()];
            for p in &pieces {
                let n = line_of(p.2.1);
                starts[n] = starts[n].min(p.1);
            }
            for (mark, x, base, g) in pieces {
                let Some(seg) = marks.iter().position(|m| m.as_raw() as usize == mark) else { continue };
                let Some(g) = g.or_else(|| arts[seg].clone()) else { continue };
                let k = &l.segs[seg].look;
                let n = line_of(base.1);
                // Наклон вбок отсчитывается от верха своей строки.
                let (row, up) = rows.get(n).map_or((0.0, 0.0), |r| (r.1, r.2));
                let [sx, sy] = [k.shear[0] * wide(k), k.shear[1] / wide(k)];
                let (left, off) = ((x - m.left) * rx, (x - starts[n]) * rx);
                let m = Matrix3x2 { m11: rx, m12: sy * rx, m21: sx, m22: 1.0, m31: left + sx * (up + base.0), m32: row + base.0 + sy * off };
                let shape: ID2D1Geometry = self.d2.CreateTransformedGeometry(&g, &m)?.cast()?;
                parts.push(Part { seg, sing: l.segs[seg].sing, ..self.part(doc, shape, k, ky, v.pixel) });
            }
            if plate.is_some() && first.boxed {
                for p in &mut parts {
                    (p.border, p.line, p.shadow) = ([0.0; 2], None, [0.0; 2]);
                }
            }
            if let Some(p) = plate {
                parts.insert(0, p);
            }
            Ok(Block::new(m.width * rx, y, parts))
        }
    }

    /// Букв может не быть в шрифте, тогда DirectWrite берёт другой в том же кегле. Но размер в ASS
    /// это высота строки: у каждого шрифта из него выходит свой кегль.
    fn level(&self, t: &IDWriteTextLayout, ranges: &[DWRITE_TEXT_RANGE], segs: &[Seg], ky: f32) -> Result<()> {
        let eye = ComObject::new(Pen { d2: self.d2.clone(), out: Mutex::new(vec![]), faces: Some(Mutex::new(vec![])), lying: vec![] });
        unsafe { t.Draw(None, &eye.to_interface::<IDWriteTextRenderer>(), 0.0, 0.0)? };
        for (from, n, em, now) in eye.faces.as_ref().unwrap().lock().unwrap().iter().copied() {
            let Some(i) = ranges.iter().position(|r| (r.startPosition..r.startPosition + r.length).contains(&from)) else { continue };
            let k = &segs[i].look;
            let want = (k.size * k.sy * ky).clamp(0.1, 5000.0) * em;
            if (want / now - 1.0).abs() > 0.01 {
                let r = DWRITE_TEXT_RANGE { startPosition: from, length: n };
                unsafe {
                    let mut set = 0.0;
                    t.GetFontSize(from, &mut set, None)?;
                    t.SetFontSize(set * want / now, r)?;
                }
            }
        }
        Ok(())
    }

    /// Толщина обводки; без ScaledBorderAndShadow она задана в точках видео.
    fn thick(&self, doc: &Doc, v: f32, ky: f32, pixel: f32) -> f32 {
        v * if doc.scaled { ky } else { pixel }
    }

    /// Размытие в точках экрана; числа как у libass.
    fn blur(&self, k: &Look, ky: f32) -> f32 {
        let b = (k.blur * ky * 0.85).hypot((k.soft * 0.5).sqrt());
        if b > 0.05 { b } else { 0.0 }
    }

    fn part(&self, doc: &Doc, shape: ID2D1Geometry, k: &Look, ky: f32, pixel: f32) -> Part {
        let [border, shadow] = [k.border, k.shadow].map(|p| p.map(|v| self.thick(doc, v, ky, pixel)));
        let line = if border[0] == border[1] { None } else { self.uneven(&shape, border).ok() };
        Part {
            area: bounds(&shape, border[0].max(border[1])),
            line,
            turn: k.turn.map(f32::to_radians),
            blur: self.blur(k, ky),
            shape,
            fill: k.fill,
            second: k.second,
            edge: k.edge,
            shade: k.shade,
            border,
            shadow,
            seg: 0,
            sing: None,
        }
    }

    /// Обводка разной толщины: сжимаем контур так, чтобы она стала ровной, обводим и растягиваем назад.
    fn uneven(&self, g: &ID2D1Geometry, border: Point) -> Result<ID2D1Geometry> {
        let [x, y] = border.map(|v| v.max(0.02));
        let scale = |x: f32, y: f32| Matrix3x2 { m11: x, m12: 0.0, m21: 0.0, m22: y, m31: 0.0, m32: 0.0 };
        unsafe {
            let small = self.d2.CreateTransformedGeometry(g, &scale(1.0 / x, 1.0 / y))?.cast()?;
            let line = self.around(&small, 1.0, 0.1 / x.max(y).max(1.0))?;
            self.d2.CreateTransformedGeometry(&line, &scale(x, y))?.cast()
        }
    }

    /// Рисунок и его размер. К углу рисунок не прижимаем: так делает эталон.
    fn art(&self, s: &Seg, kx: f32, ky: f32) -> Result<(ID2D1Geometry, f32, f32)> {
        let (x, y) = (s.draw * s.look.sx * kx, s.draw * s.look.sy * ky);
        let steps = drawing(&s.text);
        let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
        for q in &steps {
            let all = match q {
                Step::Move(p) | Step::Line(p) => [*p; 3],
                Step::Curve(a, b, c) => [*a, *b, *c],
            };
            for [a, b] in all {
                lo = [lo[0].min(a * x), lo[1].min(b * y)];
                hi = [hi[0].max(a * x), hi[1].max(b * y)];
            }
        }
        Ok((outline(&self.d2, &steps, |[a, b]| Vector2 { x: a * x, y: b * y }, None)?, (hi[0] - lo[0]).max(0.0), (hi[1] - lo[1]).max(0.0)))
    }

    /// Рисунок вместо текста: подложки и маски надписей.
    fn drawn(&self, doc: &Doc, s: &Seg, kx: f32, ky: f32, pixel: f32) -> Result<Block> {
        let (mut g, w, h) = self.art(s, kx, ky)?;
        if s.look.shear != [0.0; 2] {
            let k = if s.look.sy > 0.0 { s.look.sx / s.look.sy } else { 1.0 };
            let m = Matrix3x2 { m11: 1.0, m12: s.look.shear[1] / k.max(0.01), m21: s.look.shear[0] * k, m22: 1.0, m31: 0.0, m32: 0.0 };
            g = unsafe { self.d2.CreateTransformedGeometry(&g, &m)?.cast()? };
        }
        Ok(Block::new(w, h, vec![self.part(doc, g, &s.look, ky, pixel)]))
    }

    fn font(&mut self, k: &Look) -> Font {
        let key = (k.font.clone(), k.weight >= 600, k.italic);
        if let Some(f) = self.faces.get(&key) {
            return f.clone();
        }
        let f = [k.font.trim_start_matches('@'), "Arial", "Segoe UI"].iter().find_map(|n| self.find(n, k)).unwrap_or(Font {
            set: None,
            family: "Segoe UI".into(),
            weight: DWRITE_FONT_WEIGHT(k.weight as i32),
            style: DWRITE_FONT_STYLE_NORMAL,
            stretch: DWRITE_FONT_STRETCH_NORMAL,
            em: 0.75,
            up: 0.8,
        });
        // Шрифтов в файле бывает много, но столько сразу не нужно никогда.
        if self.faces.len() >= 64 {
            self.faces.clear();
        }
        self.faces.insert(key, f.clone());
        f
    }

    /// Ищет по имени семейства, полному имени и имени PostScript.
    fn find(&self, name: &str, k: &Look) -> Option<Font> {
        let name = HSTRING::from(name);
        for (set, all) in &self.sets {
            for id in [DWRITE_FONT_PROPERTY_ID_WIN32_FAMILY_NAME, DWRITE_FONT_PROPERTY_ID_FULL_NAME, DWRITE_FONT_PROPERTY_ID_POSTSCRIPT_NAME] {
                let p = DWRITE_FONT_PROPERTY { propertyId: id, propertyValue: PCWSTR(name.as_ptr()), localeName: PCWSTR::null() };
                unsafe {
                    let Ok(s) = set.GetMatchingFonts2(&[p]) else { continue };
                    let faces = (0..s.GetFontCount().min(40)).filter_map(|i| s.GetFontFaceReference(i).ok()?.CreateFontFace().ok());
                    let far = |f: &IDWriteFontFace3| (f.GetWeight().0 - k.weight as i32).abs() + if (f.GetStyle() != DWRITE_FONT_STYLE_NORMAL) == k.italic { 0 } else { 2000 };
                    let Some(f) = faces.min_by_key(far) else { continue };
                    let names = f.GetFamilyNames().ok()?;
                    let mut n = vec![0; names.GetStringLength(0).ok()? as usize + 1];
                    names.GetString(0, &mut n).ok()?;
                    let (em, up) = metrics(&f);
                    // Нет жирного начертания: пусть DirectWrite утолщит сам.
                    let bold = k.weight >= 600 && f.GetWeight().0 < 600;
                    return Some(Font {
                        set: all.clone(),
                        family: HSTRING::from_wide(&n[..n.len() - 1]),
                        weight: if bold { DWRITE_FONT_WEIGHT_BOLD } else { f.GetWeight() },
                        style: if k.italic && f.GetStyle() == DWRITE_FONT_STYLE_NORMAL { DWRITE_FONT_STYLE_ITALIC } else { f.GetStyle() },
                        stretch: f.GetStretch(),
                        em,
                        up,
                    });
                }
            }
        }
        None
    }
}

/// Контур из команд рисунка; around: прямоугольник, из которого контур вырезается.
fn outline(d2: &ID2D1Factory, steps: &[Step], p: impl Fn(Point) -> Vector2, around: Option<R>) -> Result<ID2D1Geometry> {
    unsafe {
        let g = d2.CreatePathGeometry()?;
        let sink = g.Open()?;
        sink.SetFillMode(D2D1_FILL_MODE_WINDING);
        let mut open = false;
        for q in steps {
            match q {
                Step::Move(a) => {
                    if open {
                        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
                    }
                    sink.BeginFigure(p(*a), D2D1_FIGURE_BEGIN_FILLED);
                    open = true;
                }
                Step::Line(a) if open => sink.AddLine(p(*a)),
                Step::Curve(a, b, c) if open => sink.AddBezier(&D2D1_BEZIER_SEGMENT { point1: p(*a), point2: p(*b), point3: p(*c) }),
                _ => {}
            }
        }
        if open {
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        }
        sink.Close()?;
        let Some(r) = around else { return g.cast() };
        let (all, out) = (d2.CreateRectangleGeometry(&r.d2d())?, d2.CreatePathGeometry()?);
        let sink = out.Open()?;
        all.CombineWithGeometry(&g, D2D1_COMBINE_MODE_EXCLUDE, None, 0.25, &sink)?;
        sink.Close()?;
        out.cast()
    }
}

/// Пересчитывает точки контура по одной.
#[implement(ID2D1SimplifiedGeometrySink)]
struct Bend {
    to: ID2D1GeometrySink,
    f: Box<dyn Fn(Vector2) -> Vector2 + Send + Sync>,
}

impl ID2D1SimplifiedGeometrySink_Impl for Bend_Impl {
    fn SetFillMode(&self, m: D2D1_FILL_MODE) {
        unsafe { self.to.SetFillMode(m) }
    }
    fn SetSegmentFlags(&self, f: D2D1_PATH_SEGMENT) {
        unsafe { self.to.SetSegmentFlags(f) }
    }
    fn BeginFigure(&self, p: &Vector2, b: D2D1_FIGURE_BEGIN) {
        unsafe { self.to.BeginFigure((self.f)(*p), b) }
    }
    fn AddLines(&self, p: *const Vector2, n: u32) {
        for p in unsafe { std::slice::from_raw_parts(p, n as usize) } {
            unsafe { self.to.AddLine((self.f)(*p)) }
        }
    }
    fn AddBeziers(&self, p: *const D2D1_BEZIER_SEGMENT, n: u32) {
        for b in unsafe { std::slice::from_raw_parts(p, n as usize) } {
            unsafe { self.to.AddBezier(&D2D1_BEZIER_SEGMENT { point1: (self.f)(b.point1), point2: (self.f)(b.point2), point3: (self.f)(b.point3) }) }
        }
    }
    fn EndFigure(&self, e: D2D1_FIGURE_END) {
        unsafe { self.to.EndFigure(e) }
    }
    fn Close(&self) -> Result<()> {
        Ok(())
    }
}

/// Контур, каждую точку которого пересчитали.
fn bent(d2: &ID2D1Factory, g: &ID2D1Geometry, f: impl Fn(Vector2) -> Vector2 + Send + Sync + 'static) -> Result<ID2D1Geometry> {
    unsafe {
        let out = d2.CreatePathGeometry()?;
        let sink = out.Open()?;
        let b = ComObject::new(Bend { to: sink.clone(), f: Box::new(f) });
        g.Simplify(D2D1_GEOMETRY_SIMPLIFICATION_OPTION_CUBICS_AND_LINES, None, 0.1, &b.to_interface::<ID2D1SimplifiedGeometrySink>())?;
        sink.Close()?;
        out.cast()
    }
}

fn bounds(g: &ID2D1Geometry, border: f32) -> D2D_RECT_F {
    let r = unsafe { g.GetBounds(None) }.unwrap_or_default();
    let p = border + 1.0;
    D2D_RECT_F { left: r.left - p, top: r.top - p, right: r.right + p, bottom: r.bottom + p }
}

/// Кегль относительно высоты строки и доля строки над базовой линией, как считает GDI.
fn metrics(f: &IDWriteFontFace) -> (f32, f32) {
    unsafe {
        let mut m = DWRITE_FONT_METRICS::default();
        f.GetMetrics(&mut m);
        let (mut up, mut down) = (m.ascent as f32, m.descent as f32);
        let (mut p, mut n, mut ctx, mut ok) = (std::ptr::null_mut(), 0, std::ptr::null_mut(), BOOL(0));
        if f.TryGetFontTable(u32::from_le_bytes(*b"OS/2"), &mut p, &mut n, &mut ctx, &mut ok).is_ok() && ok.as_bool() {
            if n >= 78 && !p.is_null() {
                let b = std::slice::from_raw_parts(p as *const u8, n as usize);
                let (a, d) = (u16::from_be_bytes([b[74], b[75]]) as f32, u16::from_be_bytes([b[76], b[77]]) as f32);
                if a + d > 0.0 {
                    (up, down) = (a, d);
                }
            }
            f.ReleaseFontTable(ctx);
        }
        let h = (up + down).max(1.0);
        (m.designUnitsPerEm as f32 / h, up / h)
    }
}

/// Буквы, которые пишут справа налево.
fn backwards(c: char) -> bool {
    matches!(c as u32, 0x590..=0x8FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF)
}

/// Кусок текста: метка вида, x, (сдвиг от базовой линии, она сама), контур.
/// Без контура: рисунок, он уже готов.
type Piece = (usize, f32, (f32, f32), Option<ID2D1Geometry>);

/// Место для рисунка среди букв.
#[implement(IDWriteInlineObject)]
struct Art {
    w: f32,
    h: f32,
}

impl IDWriteInlineObject_Impl for Art_Impl {
    fn Draw(&self, ctx: *const std::ffi::c_void, to: Ref<IDWriteTextRenderer>, x: f32, y: f32, side: BOOL, back: BOOL, mark: Ref<IUnknown>) -> Result<()> {
        unsafe { to.ok()?.DrawInlineObject(Some(ctx), x, y + self.h / 2.0, None, side.as_bool(), back.as_bool(), mark.as_ref()) }
    }
    fn GetMetrics(&self) -> Result<DWRITE_INLINE_OBJECT_METRICS> {
        Ok(DWRITE_INLINE_OBJECT_METRICS { width: self.w, height: self.h, baseline: self.h, supportsSideways: false.into() })
    }
    fn GetOverhangMetrics(&self) -> Result<DWRITE_OVERHANG_METRICS> {
        Ok(Default::default())
    }
    fn GetBreakConditions(&self, a: *mut DWRITE_BREAK_CONDITION, b: *mut DWRITE_BREAK_CONDITION) -> Result<()> {
        unsafe { (*a, *b) = (DWRITE_BREAK_CONDITION_NEUTRAL, DWRITE_BREAK_CONDITION_NEUTRAL) };
        Ok(())
    }
}

/// Собирает контуры букв вместо рисования.
#[implement(IDWriteTextRenderer)]
struct Pen {
    d2: ID2D1Factory,
    out: Mutex<Vec<Piece>>,
    /// Вместо контуров записать, какими шрифтами набран текст: место, длина, кегль на единицу
    /// высоты и нынешний кегль.
    faces: Option<Mutex<Vec<(u32, u32, f32, f32)>>>,
    /// Метки кусков, где иероглифы кладём на бок.
    lying: Vec<usize>,
}

impl Pen {
    fn bar(&self, mark: Ref<IUnknown>, x: f32, y: f32, w: f32, off: f32, h: f32) -> Result<()> {
        let r = D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: h };
        let g = unsafe { self.d2.CreateRectangleGeometry(&r)?.cast()? };
        self.out.lock().unwrap().push((mark.as_ref().map_or(0, |m| m.as_raw() as usize), x, (off, y), Some(g)));
        Ok(())
    }
}

impl IDWritePixelSnapping_Impl for Pen_Impl {
    fn IsPixelSnappingDisabled(&self, _: *const std::ffi::c_void) -> Result<BOOL> {
        Ok(true.into())
    }
    fn GetCurrentTransform(&self, _: *const std::ffi::c_void, m: *mut DWRITE_MATRIX) -> Result<()> {
        unsafe { *m = DWRITE_MATRIX { m11: 1.0, m22: 1.0, ..Default::default() } };
        Ok(())
    }
    fn GetPixelsPerDip(&self, _: *const std::ffi::c_void) -> Result<f32> {
        Ok(1.0)
    }
}

impl IDWriteTextRenderer_Impl for Pen_Impl {
    fn DrawGlyphRun(&self, _: *const std::ffi::c_void, x: f32, y: f32, _: DWRITE_MEASURING_MODE, run: *const DWRITE_GLYPH_RUN, about: *const DWRITE_GLYPH_RUN_DESCRIPTION, mark: Ref<IUnknown>) -> Result<()> {
        unsafe {
            let r = &*run;
            let Some(face) = r.fontFace.as_ref() else { return Ok(()) };
            if let Some(v) = &self.faces {
                if let Some(d) = about.as_ref() {
                    v.lock().unwrap().push((d.textPosition, d.stringLength, metrics(face).0, r.fontEmSize));
                }
                return Ok(());
            }
            let id = mark.as_ref().map_or(0, |m| m.as_raw() as usize);
            let letter = about.as_ref().filter(|d| d.stringLength > 0).map_or(0, |d| *d.string.0);
            if self.lying.contains(&id) && letter >= 0x2F1 && r.bidiLevel % 2 == 0 && !r.glyphAdvances.is_null() {
                let (em, up) = metrics(face);
                let middle = (up - 0.5) * r.fontEmSize / em;
                let mut x = x;
                for i in 0..r.glyphCount as usize {
                    let wide = *r.glyphAdvances.add(i);
                    let g = self.d2.CreatePathGeometry()?;
                    let sink = g.Open()?;
                    sink.SetFillMode(D2D1_FILL_MODE_WINDING);
                    face.GetGlyphRunOutline(r.fontEmSize, r.glyphIndices.add(i), None, None, 1, false, false, &sink)?;
                    sink.Close()?;
                    let m = Matrix3x2 { m11: 0.0, m12: -1.0, m21: 1.0, m22: 0.0, m31: wide / 2.0 + middle, m32: wide / 2.0 - middle };
                    self.out.lock().unwrap().push((id, x, (0.0, y), Some(self.d2.CreateTransformedGeometry(&g, &m)?.cast()?)));
                    x += wide;
                }
                return Ok(());
            }
            let some = |p: *const f32| (!p.is_null()).then_some(p);
            let g = self.d2.CreatePathGeometry()?;
            let sink = g.Open()?;
            sink.SetFillMode(D2D1_FILL_MODE_WINDING);
            let offs = (!r.glyphOffsets.is_null()).then_some(r.glyphOffsets);
            face.GetGlyphRunOutline(r.fontEmSize, r.glyphIndices, some(r.glyphAdvances), offs, r.glyphCount, r.isSideways.as_bool(), r.bidiLevel % 2 == 1, &sink)?;
            sink.Close()?;
            self.out.lock().unwrap().push((mark.as_ref().map_or(0, |m| m.as_raw() as usize), x, (0.0, y), Some(g.cast()?)));
        }
        Ok(())
    }
    fn DrawUnderline(&self, _: *const std::ffi::c_void, x: f32, y: f32, u: *const DWRITE_UNDERLINE, mark: Ref<IUnknown>) -> Result<()> {
        let u = unsafe { &*u };
        self.bar(mark, x, y, u.width, u.offset, u.thickness)
    }
    fn DrawStrikethrough(&self, _: *const std::ffi::c_void, x: f32, y: f32, u: *const DWRITE_STRIKETHROUGH, mark: Ref<IUnknown>) -> Result<()> {
        let u = unsafe { &*u };
        self.bar(mark, x, y, u.width, u.offset, u.thickness)
    }
    fn DrawInlineObject(&self, _: *const std::ffi::c_void, x: f32, y: f32, _: Ref<IDWriteInlineObject>, _: BOOL, _: BOOL, mark: Ref<IUnknown>) -> Result<()> {
        self.out.lock().unwrap().push((mark.as_ref().map_or(0, |m| m.as_raw() as usize), x, (0.0, y), None));
        Ok(())
    }
}
