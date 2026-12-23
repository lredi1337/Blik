//! Состояние плеера и управление им. Отрисовка лежит в ui.rs.

use crate::assdraw::{Painter, View as SubView};
use crate::ff::{self, Ff};
use crate::files::{self, Config, Kind, Tags};
use crate::gfx::{Gfx, R};
use crate::gpu::{Decoders, Decoding, Watch};
use crate::image::{self, Gif, Img};
use crate::keys::{self, Do, Keys};
use crate::lang::{self, Label, tr, trf};
use crate::mf::{Ctx, Mf};
use crate::settings::{self as set, Job, Line, Opts, TABS};
use crate::sound;
use crate::subs::{self, Lines};
use crate::ui::ROW;
use crate::{WM_FF, WM_MF, WM_SOUND, WM_WAKE};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub enum Act {
    Minimize,
    Maximize,
    Close,
    Fullscreen(bool),
    Title(String),
    Top(bool),
    Reveal(PathBuf),
    Register,
    Recycle { path: PathBuf, next: Option<PathBuf> },
    /// add: выбранное добавить в очередь, а не открыть.
    OpenDialog { add: bool },
    SaveList,
}

enum Msg {
    Img { path: PathBuf, img: Option<Img> },
    List { of: PathBuf, list: Vec<PathBuf> },
    Probe { id: u32, info: Option<ff::Info> },
    Tags { id: u32, tags: Tags },
    /// Сведения только для статистики.
    Info { id: u32, info: Option<ff::Info> },
    Shot { ok: bool },
    Bars { id: u32, area: ff::Area },
    /// mute: Media Foundation не нашла в файле звука.
    Tracks { id: u32, mute: bool, info: ff::Info, files: Vec<(PathBuf, Label)>, sounds: Vec<(PathBuf, Label)> },
    /// Номер загрузки отсекает ответы отменённых; done: файл прочитан целиком.
    Subs { load: u32, cues: Lines, done: bool },
    /// Кадр для полосы времени: номер места, размер и точки.
    Look { load: u32, key: i32, size: (u32, u32), px: Option<Vec<u8>> },
    /// Шрифты, вложенные в видео.
    Fonts { id: u32, files: Vec<PathBuf> },
}

pub enum Engine {
    None,
    Mf(Mf),
    Ff(Ff),
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Id {
    /// Язык на экране первого запуска: номер в lang::ALL.
    Pick(u8),
    Seek,
    Volume,
    Mute,
    Prev,
    Play,
    Next,
    Speed,
    Loop,
    /// Повтор фрагмента.
    Ab,
    /// Таймер сна.
    Sleep,
    /// Время: щелчок меняет прошедшее на оставшееся.
    Clock,
    Full,
    Crop,
    /// Следующая глава.
    Chapter,
    Tracks,
    More,
    /// Строка меню.
    Row(u16),
    /// Крестик в строке очереди.
    Drop(u16),
    /// Кнопки в заголовке очереди.
    ListAdd,
    ListSave,
    /// Показать очередь.
    List,
    /// Недавний файл на стартовом экране.
    Recent(u8),
    /// Кнопки «−» и «+» в строке меню: что меняем (settings::SPEED и другие) и в какую сторону.
    Adj(u8, i8),
    /// Окно настроек: строка, стрелки в ней, раздел, крестик.
    Set(u8),
    SetBy(u8, i8),
    Tab(u8),
    Shut,
    /// Пустое место меню: щелчок сквозь него не проходит.
    Blank,
    Back,
    Forward,
    ZoomLabel,
    Rotate,
    Open,
    Min,
    Max,
    Close,
}

pub enum SubSrc {
    File(PathBuf),
    Inner(usize),
}

/// Строки меню «озвучка и субтитры».
#[derive(Clone, Copy, PartialEq)]
pub enum Item {
    Head(&'static str),
    Audio(usize),
    NoSubs,
    Sub(usize),
    /// Недавний файл.
    Recent(usize),
    ListHead,
    /// Файл в очереди.
    File(usize),
    /// Звуковое устройство.
    Device(usize),
    Do(Cmd),
    /// Строка с «−» и «+».
    Step(u8),
}

/// Что сейчас показывает меню.
#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Tracks,
    /// Короткое меню по правой кнопке.
    Quick,
    Recent,
    /// Очередь: свой плейлист или файлы папки.
    List,
    /// Звуковые устройства.
    Sound,
}

/// Команды меню по правой кнопке.
#[derive(Clone, Copy, PartialEq)]
pub enum Cmd {
    Shot,
    Loop,
    Top,
    Reveal,
    Delete,
    Settings,
    Recent,
    Goto,
    Sound,
    Ab,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Cursor {
    Arrow,
    Hidden,
    /// Ладонь: фото можно схватить.
    Grab,
    /// Кулачок: фото тянут.
    Grabbing,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Drag {
    Seek,
    Volume,
    Pan(f32, f32),
    /// Строку очереди тянут на другое место.
    Row(usize),
}

pub struct Photo {
    path: PathBuf,
    pub bmp: ID2D1Bitmap1,
    /// Размер в файле до поворота.
    pub size: (f32, f32),
    pub orient: u8,
    pub full: bool,
    gif: Option<Gif>,
}

/// Масштаб и сдвиг; сдвиг считается от центра окна, в пикселях экрана.
#[derive(Clone, Copy, PartialEq)]
pub struct View {
    pub k: f32,
    pub x: f32,
    pub y: f32,
}

const T_UI: usize = 1;
const T_GIF: usize = 2;
const T_RECOVER: usize = 3;
const T_SUB: usize = 4;
const T_REST: usize = 5;
const T_SHIFT: usize = 6;
const T_FREE: usize = 7;
const T_SOUND: usize = 8;
const T_LOOK: usize = 9;
const T_AB: usize = 10;
const T_SLEEP: usize = 11;
/// За сколько секунд до паузы таймер сна начинает убавлять звук.
const FADE: f32 = 10.0;
/// Отличает события звука из отдельного файла от событий видео.
const EXT: u32 = 1 << 31;
/// Самый большой кадр над полосой времени, до масштаба экрана.
pub const LOOK: (f32, f32) = (240.0, 150.0);

/// Файлы, которые человек дал к фильму: открыл вместе с ним или бросил на окно.
#[derive(Default)]
struct Own {
    film: PathBuf,
    sound: Option<PathBuf>,
    subs: Vec<PathBuf>,
    /// Что из этого включить, когда дорожки прочитаны. Гаснет, если в меню выбрали другое.
    play: bool,
    show: Option<PathBuf>,
}

/// Кадры над полосой времени.
#[derive(Default)]
pub struct Look {
    /// Место и кадр; None: достать не удалось.
    pub pics: Vec<(i32, Option<ID2D1Bitmap1>)>,
    pub shown: Option<i32>,
    busy: Option<(Instant, ff::Job)>,
    fails: u32,
    off: bool,
}

impl Look {
    /// Сколько памяти занимают кадры на самом деле: размеры у них бывают разные.
    fn bytes(&self) -> usize {
        let size = |b: &ID2D1Bitmap1| unsafe { b.GetPixelSize() };
        self.pics.iter().filter_map(|p| p.1.as_ref()).map(size).map(|s| s.width as usize * s.height as usize * 4).sum()
    }
}

/// Сколько кадров над полосой держим: по числу и по памяти, при крупном масштабе экрана кадры больше.
const LOOKS: usize = 32;
const LOOK_ROOM: usize = 6 << 20;
/// Сколько фото декодируется одновременно и сколько пикселей в соседнем фото про запас:
/// два соседних занимают не больше 32 МБ.
const JOBS: usize = 2;
const NEAR_PX: f64 = 4_194_304.0;
/// Короче трёх минут место не запоминаем и к следующей серии не переходим.
const LONG: f64 = 180.0;
pub const TITLE_H: f32 = 40.0;
pub const SPEEDS: [f64; 7] = [0.5, 0.75, 1.0, 1.25, 1.5, 1.75, 2.0];

pub struct App {
    hwnd: HWND,
    pub g: Gfx,
    pub acts: Vec<Act>,
    pub dirty: bool,
    pub modal: bool,

    pub path: Option<PathBuf>,
    pub list: Vec<PathBuf>,
    /// list собрал человек; иначе это просто файлы папки.
    pub own_list: bool,
    /// Когда пришёл последний файл от другого запуска.
    pub burst: Instant,
    pub kind: Kind,
    id: u32,

    ctx: Option<Ctx>,
    early: Option<std::thread::JoinHandle<SendCtx>>,
    pub engine: Engine,
    pub ready: bool,
    pub playing: bool,
    ended: bool,
    pub has_video: bool,
    pub frame: Option<ID2D1Bitmap1>,
    /// Анимированная картинка в видеодвижке: без панели времени, по кругу.
    pub anim: bool,
    /// Обрезка видео под окно: 0 нет, 1 наполовину, 2 полностью.
    pub crop: u8,
    /// Кадр без вшитых чёрных полос; None: ещё не искали или ищем.
    area: Option<ff::Area>,
    looking: bool,

    info: Option<ff::Info>,
    tracks_asked: bool,
    pub audios: Vec<ff::Track>,
    pub audio: usize,
    /// Дорожка, которую сейчас декодирует сама Media Foundation.
    inner: usize,
    /// Звук из отдельного файла поверх видео в Media Foundation и часы для него.
    ext: Option<Ff>,
    lead: ff::Lead,
    /// Подключённые звуковые устройства, первым идёт «как в Windows».
    pub devices: Vec<sound::Device>,
    /// Устройство, которое уже отдали Media Foundation; None: системное.
    device_now: Option<String>,
    device_watch: Option<sound::Watch>,
    /// Сколько раз меняли устройство, не закрывая файл.
    device_turns: u32,
    /// Media Foundation действительно играет, а не готовится.
    rolling: bool,
    /// Озвучка и субтитры, которые человек сам дал к фильму.
    own: Own,
    pub subs: Vec<(Label, SubSrc)>,
    pub sub: Option<usize>,
    pub cues: Lines,
    /// Рисует субтитры ASS; есть, только пока они включены.
    pub painter: Option<Painter>,
    font_job: ff::Job,
    pub look: Look,
    look_load: u32,
    /// До этого времени сложные субтитры не обновляем: видео важнее.
    pub sub_rest: Instant,
    font_files: Vec<PathBuf>,
    fonts_asked: bool,
    pub sub_text: String,
    sub_job: ff::Job,
    sub_load: u32,
    /// Дорожку включил сам плеер: сообщение не нужно.
    quiet: bool,
    /// Период таймера субтитров; ноль, если он не нужен.
    sub_timer: u32,
    /// Выбор человека по названию дорожки: действует и для следующей серии.
    want_audio: Option<Label>,
    /// Some(None): субтитры выключил человек.
    want_sub: Option<Option<Label>>,
    pub opts: Opts,
    pub keys: Keys,
    /// Первый запуск: выбираем язык; какой сейчас подсвечен.
    pub picking: Option<usize>,
    /// Файлы, которые откроются после выбора языка.
    held: Vec<PathBuf>,
    /// Строка в разделе «Язык»: 0 как в Windows.
    pub lang: usize,
    /// Строка клавиш, которая ждёт нажатия, и что вышло в прошлый раз.
    pub grab: Option<usize>,
    pub note: String,
    /// Открытый раздел окна настроек.
    pub settings: Option<u8>,
    /// Статистика поверх картинки и когда её обновляли.
    pub stats: Option<Vec<(&'static str, String)>>,
    stats_at: Instant,
    decoders: Option<Decoders>,
    watch: Watch,
    /// Куда вернуться после сбоя видеокарты или звука: файл, место, шло ли видео.
    back: Option<(PathBuf, f64, bool)>,
    /// Открыто файлов и скольким понадобился ffmpeg: раньше и с этого запуска.
    opened: [(u32, u32); 2],
    by_ff: u32,
    /// Опасное действие ждёт второго щелчка.
    pub sure: Option<Job>,
    /// Недокрученное колесо при листании фото.
    flip: f32,
    /// Набираемое время для перехода; None: окошко закрыто.
    pub ask: Option<String>,
    pub menu: bool,
    pub page: Page,
    /// Меню открыто в этой точке; None: над кнопками справа внизу.
    pub menu_at: Option<(f32, f32)>,
    /// Недавние файлы и пояснения к ним; читаем, только когда их видно.
    pub recent: Vec<(PathBuf, String)>,
    /// Открытое, но ещё не записанное в недавние.
    visited: Vec<PathBuf>,
    /// Сдвиг звука и субтитров в секундах; больше нуля: позже.
    pub shift: [f64; 2],
    /// Поверх всех окон.
    pub top: bool,
    busy_shot: bool,
    pub scroll: usize,
    seek_to: Option<f64>,
    seek_wait: Option<(f64, bool)>,

    pub photo: Option<Photo>,
    loading_full: bool,
    cache: Vec<(PathBuf, Img)>,
    /// Фото, которые декодируются сейчас, и очередь за ними.
    pending: Vec<PathBuf>,
    queue: Vec<(PathBuf, (u32, u32))>,
    fit: bool,
    pub turns: u8,
    pub view: View,
    pub target: View,

    pub tags: Tags,
    pub art: Option<(ID2D1Bitmap1, ID2D1Bitmap1)>,

    pub volume: f32,
    pub muted: bool,
    pub rate: usize,
    pub looped: bool,
    /// Повтор фрагмента: начало и конец, если он уже отмечен.
    pub ab: Option<(f64, Option<f64>)>,
    /// Играем до конца фрагмента, а не за ним: туда могли перемотать нарочно.
    ab_in: bool,
    /// Вариант таймера сна (settings::SLEEP_MIN) и когда он сработает.
    pub sleep: usize,
    sleep_at: Option<Instant>,
    /// Насколько таймер сна убавил звук; 1: не трогал.
    fade: f32,
    pub full: bool,
    pub maximized: bool,

    pub mouse: (f32, f32),
    raw: (i32, i32),
    pub inside: bool,
    pub hover: Option<Id>,
    /// Плавный отклик кнопок: (кнопка, наведение 0..1, нажатие 0..1).
    pub fx: Vec<(Id, f32, f32)>,
    pub drag: Option<Drag>,
    pub press: Option<Id>,
    press_at: (f32, f32),
    body: bool,
    moved: Instant,
    pub alpha: f32,
    pub last: Instant,
    ticking: bool,
    awake: bool,
    pub toast: Option<(String, Instant)>,
    pub error: Option<String>,

    tx: Sender<Msg>,
    rx: Receiver<Msg>,
}

/// Объекты MF не привязаны к потоку, но windows-rs об этом не знает.
struct SendCtx(windows::core::Result<Ctx>);
unsafe impl Send for SendCtx {}

fn spawn(tx: &Sender<Msg>, hwnd: HWND, f: impl FnOnce() -> Msg + Send + 'static) {
    let (tx, hwnd) = (tx.clone(), hwnd.0 as isize);
    std::thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = tx.send(f());
        let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
        CoUninitialize();
    });
}

fn decode(p: PathBuf, fit: (u32, u32)) -> Msg {
    let img = image::load(&p, fit).ok().or_else(|| image::load_mem(&ff::still(&p)?, fit).ok());
    Msg::Img { path: p, img }
}

/// «0,15» или «1,5».
pub fn seconds(v: f64) -> String {
    let s = format!("{v:.2}");
    lang::dec(s.strip_suffix('0').unwrap_or(&s))
}

/// Форматы, в которых распространяют озвучку к фильмам.
fn is_voice(p: &Path) -> bool {
    let ext = p.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    matches!(ext.as_str(), "mka" | "aac" | "ac3" | "eac3" | "dts" | "dtshd" | "thd" | "flac")
}

fn is_svg(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"))
}

impl App {
    pub fn new(hwnd: HWND, w: u32, h: u32, dpi: f32, cfg: &Config, first: Option<&Path>) -> windows::core::Result<App> {
        let (tx, rx) = channel();
        // Устройство D3D создаётся ~200 мс. За это время успеваем прочитать
        // фото или подготовить Media Foundation.
        let (mut pending, mut early) = (vec![], None);
        match first.and_then(|p| Some((p, files::kind(p)?))) {
            Some((p, Kind::Image)) if !is_svg(p) && !files::animated_still(p) => {
                let q = p.to_path_buf();
                pending.push(q.clone());
                spawn(&tx, hwnd, move || decode(q, (w, h)));
            }
            Some((_, Kind::Video | Kind::Audio)) => {
                early = Some(std::thread::spawn(|| unsafe {
                    // Без CoUninitialize: объекты живут дольше этого потока.
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    SendCtx(Ctx::new())
                }));
            }
            _ => {}
        }
        sound::choose(cfg.device.clone());
        let v = View { k: 1.0, x: 0.0, y: 0.0 };
        Ok(App {
            hwnd,
            g: Gfx::new(hwnd, w, h, dpi)?,
            acts: vec![],
            dirty: true,
            modal: false,
            path: None,
            list: vec![],
            own_list: false,
            burst: Instant::now(),
            kind: Kind::Image,
            id: 0,
            ctx: None,
            early,
            engine: Engine::None,
            ready: false,
            playing: false,
            ended: false,
            has_video: false,
            frame: None,
            anim: false,
            crop: cfg.opts[set::CROP],
            area: None,
            looking: false,
            info: None,
            tracks_asked: false,
            audios: vec![],
            audio: 0,
            inner: 0,
            ext: None,
            lead: ff::Clock::lead(),
            devices: vec![],
            device_now: None,
            device_watch: cfg.device.as_ref().and_then(|_| sound::Watch::new(hwnd, WM_SOUND)),
            device_turns: 0,
            rolling: false,
            own: Own::default(),
            subs: vec![],
            sub: None,
            cues: Lines::default(),
            painter: None,
            font_job: ff::Job::default(),
            look: Look::default(),
            look_load: 0,
            sub_rest: Instant::now(),
            font_files: vec![],
            fonts_asked: false,
            sub_text: String::new(),
            sub_job: ff::Job::default(),
            sub_load: 0,
            quiet: false,
            sub_timer: 0,
            want_audio: None,
            want_sub: None,
            opts: cfg.opts,
            keys: cfg.keys,
            picking: None,
            held: vec![],
            lang: lang::ALL.iter().position(|l| l.tag == cfg.lang).map_or(0, |n| n + 1),
            grab: None,
            note: String::new(),
            settings: None,
            stats: None,
            stats_at: Instant::now(),
            decoders: None,
            watch: Watch::default(),
            back: None,
            opened: [cfg.opened, (0, 0)],
            by_ff: 0,
            sure: None,
            flip: 0.0,
            ask: None,
            menu: false,
            page: Page::Tracks,
            menu_at: None,
            recent: vec![],
            visited: vec![],
            shift: [0.0; 2],
            top: false,
            busy_shot: false,
            scroll: 0,
            seek_to: None,
            seek_wait: None,
            photo: None,
            loading_full: false,
            cache: vec![],
            pending,
            queue: vec![],
            fit: true,
            turns: 0,
            view: v,
            target: v,
            tags: Tags::default(),
            art: None,
            volume: cfg.volume,
            muted: false,
            rate: 2,
            looped: false,
            ab: None,
            ab_in: false,
            sleep: 0,
            sleep_at: None,
            fade: 1.0,
            full: false,
            maximized: cfg.max,
            mouse: (-1.0, -1.0),
            raw: (-1, -1),
            inside: false,
            hover: None,
            fx: vec![],
            drag: None,
            press: None,
            press_at: (0.0, 0.0),
            body: false,
            moved: Instant::now(),
            alpha: 1.0,
            last: Instant::now(),
            ticking: false,
            awake: false,
            toast: None,
            error: None,
            tx,
            rx,
        })
    }

    // ---------- открытие ----------

    fn spawn(&self, f: impl FnOnce() -> Msg + Send + 'static) {
        spawn(&self.tx, self.hwnd, f);
    }

    fn drop_engine(&mut self) {
        if matches!(self.engine, Engine::Mf(_)) {
            let _ = self.g.set_video(None);
        }
        self.engine = Engine::None;
        self.ext = None;
        self.frame = None;
        self.ready = false;
        self.ended = false;
        self.has_video = false;
        self.seek_to = None;
        self.seek_wait = None;
    }

    fn stop(&mut self) {
        self.remember_place();
        self.sub_job.cancel();
        self.sub_load += 1;
        self.cues = Lines::default();
        self.drop_fonts();
        self.drop_look();
        self.ask = None;
        // Очередь остаётся открытой: в ней видно, что заиграло.
        self.menu &= self.page == Page::List;
        self.drop_engine();
        self.playing = false;
        self.anim = false;
        self.drag = None;
    }

    fn drop_look(&mut self) {
        if let Some((_, job)) = self.look.busy.take() {
            job.cancel();
        }
        // Ответ отменённого задания уже не примем.
        self.look_load += 1;
        self.look = Look::default();
    }

    /// Мышь ушла с полосы времени: кадры ещё подождут, вдруг вернётся.
    fn drop_look_later(&self) {
        unsafe { SetTimer(Some(self.hwnd), T_LOOK, 15000, None) };
    }

    /// Номер места на полосе под мышью и секунды: соседние точки показывают один кадр.
    fn look_at(&self) -> (i32, f64) {
        let d = self.duration();
        let step = (d / 300.0).max(0.5);
        let n = (self.seek_at(self.mouse.0) / step).round();
        (n as i32, (n * step).min(d))
    }

    /// Готовит кадр для места под мышью. Работает один ffmpeg за раз, после него
    /// берём уже новое место, а пропущенные не нужны.
    fn update_look(&mut self) {
        if self.hover != Some(Id::Seek) || self.drag.is_some() {
            self.look.shown = None;
            return;
        }
        if self.opts[set::PREVIEW] == 0 || !self.has_video || !self.is_media() || self.look.off || self.duration() <= 0.0 {
            return;
        }
        let (key, at) = self.look_at();
        if let Some(p) = self.look.pics.iter().find(|p| p.0 == key) {
            // Не вышло: пусть лучше кадра не будет, чем чужой.
            self.look.shown = p.1.is_some().then_some(key);
            return;
        }
        let Some((i, p)) = self.info.as_ref().filter(|i| i.video && self.look.busy.is_none()).zip(self.path.clone()) else { return };
        let (w, h) = (i.full.0.max(1) as f32, i.full.1.max(1) as f32);
        let k = (LOOK.0 / w).min(LOOK.1 / h) * self.g.dpi / 96.0;
        let size = ((w * k).round().max(2.0) as u32, (h * k).round().max(2.0) as u32);
        // В коротком ролике ключевых кадров мало, а в 4K точный кадр слишком долгий.
        let (load, hdr, exact, job) = (self.look_load, i.hdr, !i.big && self.duration() <= 180.0, ff::Job::default());
        self.look.busy = Some((Instant::now(), job.clone()));
        self.spawn(move || Msg::Look { load, key, size, px: ff::preview(&p, at, size, exact, hdr, &job) });
    }

    fn got_look(&mut self, key: i32, (w, h): (u32, u32), px: Option<Vec<u8>>) {
        self.look.busy = None;
        let pic = px.and_then(|b| self.g.bitmap(w, h, &b).ok());
        self.look.fails = if pic.is_some() { 0 } else { self.look.fails + 1 };
        // Из этого файла кадры не достать, больше не пробуем.
        self.look.off |= self.look.fails >= 3;
        self.look.pics.push((key, pic));
        while self.look.pics.len() > 1 && (self.look.pics.len() > LOOKS || self.look.bytes() > LOOK_ROOM) {
            self.look.pics.remove(0);
        }
        if self.hover == Some(Id::Seek) {
            // Показываем и чуть запоздавший кадр: при быстром движении он уже близко.
            self.look.shown = self.look.pics.last().and_then(|p| p.1.is_some().then_some(key));
        } else {
            // Кадр опоздал: мышь уже ушла.
            self.drop_look_later();
        }
        self.update_look();
        self.dirty = true;
    }

    /// Убирает готовые субтитры и временные файлы шрифтов.
    pub fn drop_fonts(&mut self) {
        self.painter = None;
        self.fonts_asked = false;
        self.font_job.cancel();
        self.font_job = ff::Job::default();
        if !std::mem::take(&mut self.font_files).is_empty() {
            let _ = std::fs::remove_dir_all(font_dir(self.id));
        }
    }

    /// Записывает открытое в недавние файлы.
    fn note_visited(&mut self) {
        let v = std::mem::take(&mut self.visited);
        if !v.is_empty() && self.opts[set::RECENT] == 1 {
            files::add_recent(&v);
        }
    }

    pub fn load_recent(&mut self) {
        self.note_visited();
        self.recent = if self.opts[set::RECENT] == 1 { files::recent() } else { vec![] };
        self.dirty = true;
    }

    fn open_recent(&mut self, n: usize) {
        let Some((p, _)) = self.recent.get(n).cloned() else { return };
        if p.is_file() {
            return self.open(&p);
        }
        // Диск могли отключить, но чаще файла просто больше нет.
        files::drop_recent(&p);
        self.load_recent();
        self.say(&trf("gone", &[&p.file_name().unwrap_or_default().to_string_lossy()]));
    }

    /// Возвращает предыдущий файл; второе нажатие снова меняет их местами.
    fn open_last(&mut self) {
        if self.opts[set::RECENT] == 0 {
            return self.say(tr("recent_off"));
        }
        self.load_recent();
        let last = self.recent.iter().map(|r| &r.0).find(|p| Some(*p) != self.path.as_ref() && p.is_file()).cloned();
        match last {
            Some(p) => self.open(&p),
            None => self.say(tr("recent_none")),
        }
    }

    /// При запуске ждёт первое фото, но недолго: большое появится чуть позже окна.
    pub fn wait_photo(&mut self) {
        let start = Instant::now();
        while self.path.is_some() && self.kind == Kind::Image && !self.anim && self.photo.is_none() && self.error.is_none() && start.elapsed().as_millis() < 250 {
            std::thread::sleep(std::time::Duration::from_millis(3));
            self.wake();
        }
    }

    /// Файл от второго запуска; тот же самый заново не начинаем.
    pub fn receive(&mut self, mut v: Vec<PathBuf>) {
        // Проводник на выделенные файлы запускает плеер много раз подряд: это одна очередь.
        let burst = self.burst.elapsed().as_millis() < 700;
        self.burst = Instant::now();
        if self.picking.is_some() {
            // Язык ещё выбирают: собираем всё, что выделили в Проводнике.
            if !burst {
                self.held.clear();
            }
            self.held.append(&mut v);
            return files::sort(&mut self.held);
        }
        if v.len() != 1 {
            return self.open_many(v);
        }
        let p = v.remove(0);
        if self.path.as_ref() == Some(&p) && self.error.is_none() {
            return;
        }
        if burst && self.path.is_some() && files::kind(&p).is_some() {
            if !self.own_list {
                self.list = self.path.iter().cloned().collect();
            }
            self.append(vec![p]);
            return files::sort(&mut self.list);
        }
        self.open_many(vec![p]);
    }

    /// Открывает файл, а если их несколько или это плейлист, то составляет очередь.
    pub fn open_many(&mut self, mut v: Vec<PathBuf>) {
        if self.picking.is_some() {
            self.held = v;
            return;
        }
        if v.len() == 1 && !files::is_playlist(&v[0]) {
            return self.open(&v[0]);
        }
        // Фильм и отдельная озвучка к нему, брошенные вместе.
        let films: Vec<usize> = (0..v.len()).filter(|i| files::kind(&v[*i]) == Some(Kind::Video)).collect();
        if let [n] = films[..]
            && v.iter().enumerate().all(|(i, p)| i == n || is_voice(p) || subs::is_subs(p))
        {
            let film = v.remove(n);
            let sound = v.iter().find(|p| is_voice(p)).cloned();
            let subs: Vec<_> = v.into_iter().filter(|p| subs::is_subs(p)).collect();
            let deaf = sound.is_some() && !ff::available();
            self.own = Own { film: film.clone(), play: sound.is_some(), sound, show: subs.first().cloned(), subs };
            self.open(&film);
            if deaf {
                self.say(tr("need_ff"));
            }
            return;
        }
        let (v, full) = files::gather(v, &[]);
        let Some(first) = v.first().cloned() else { return self.say(tr("no_media_here")) };
        let n = v.len();
        (self.list, self.own_list) = (v, true);
        self.open(&first);
        self.say(&trf(if full { "queued_full" } else { "queued" }, &[&n]));
    }

    /// Добавляет в конец очереди.
    pub fn append(&mut self, v: Vec<PathBuf>) {
        if self.path.is_none() {
            return self.open_many(v);
        }
        let (v, full) = files::gather(v, &self.list);
        if v.is_empty() {
            return self.say(&if full { trf("all_full", &[&self.list.len()]) } else { tr("all_there").into() });
        }
        self.own_list = true;
        self.say(&trf(if full { "added_full" } else { "added" }, &[&v.len()]));
        self.list.extend(v);
        self.dirty = true;
    }

    /// Убирает файл из очереди; сам файл на диске остаётся.
    fn drop_row(&mut self, n: usize) {
        if n < self.list.len() && self.list.len() > 1 {
            let gone = self.list.remove(n);
            self.own_list = true;
            if self.path.as_ref() == Some(&gone) {
                let next = self.list[n.min(self.list.len() - 1)].clone();
                self.visit(&next, false);
            }
            let max = self.items().len().saturating_sub(self.rows_fit());
            self.scroll = self.scroll.min(max);
            self.hover = self.hit(self.mouse.0, self.mouse.1);
            self.dirty = true;
        }
    }

    /// Место в очереди, куда встанет строка, если её отпустить сейчас.
    pub fn slot(&self) -> usize {
        let y = self.mouse.1 - self.menu_rect().y - 6.0;
        ((y / ROW).round() as i32 + self.scroll as i32 - 1).clamp(0, self.list.len() as i32) as usize
    }

    fn move_row(&mut self, from: usize) {
        let to = self.slot();
        let to = if to > from { to - 1 } else { to };
        if to != from && from < self.list.len() {
            let p = self.list.remove(from);
            self.list.insert(to, p);
            self.own_list = true;
        }
    }

    pub fn save_list(&mut self, to: &Path) {
        let ok = files::save_playlist(to, &self.list);
        self.say(if ok { tr("list_saved") } else { tr("list_unsaved") });
    }

    /// Файлы бросили на окно.
    pub fn dropped(&mut self, mut v: Vec<PathBuf>) {
        if self.picking.is_some() {
            self.held = v;
            return;
        }
        let film = self.kind == Kind::Video && self.is_media() && !self.anim;
        // Субтитры в очередь не ставят: они всегда к нынешнему фильму.
        if self.menu && self.page == Page::List && !(film && v.iter().all(|p| subs::is_subs(p))) {
            return self.append(v);
        }
        if v.len() > 1 {
            if film && v.iter().all(|p| is_voice(p) || subs::is_subs(p)) {
                return v.iter().for_each(|p| self.dropped_one(p));
            }
            return self.open_many(v);
        }
        if let Some(p) = v.pop() {
            if files::is_playlist(&p) {
                return self.open_many(vec![p]);
            }
            self.dropped_one(&p);
        }
    }

    fn dropped_one(&mut self, p: &Path) {
        if self.kind == Kind::Video && (self.has_video || !self.ready) && !self.anim && self.is_media() && self.is_sound_for(p) {
            return self.add_sound(p.into());
        }
        self.open(p);
    }

    /// Озвучка это или просто музыка: MP3 и похожее берём, только если имя как у видео.
    fn is_sound_for(&self, p: &Path) -> bool {
        let same = || self.path.as_ref().is_some_and(|v| subs::beside(v, |p| files::kind(p) == Some(Kind::Audio)).iter().any(|s| s.0 == p));
        is_voice(p) || (files::kind(p) == Some(Kind::Audio) && same())
    }

    fn add_sound(&mut self, p: PathBuf) {
        if !ff::available() {
            return self.say(tr("need_ff"));
        }
        self.quiet = false;
        let own = self.own_files();
        (own.sound, own.play) = (Some(p), true);
        if self.info.is_some() {
            let n = self.own_track();
            self.set_audio(n.unwrap_or(0));
        } // Иначе дорожки ещё читаются, и включит её got_tracks.
    }

    /// Файлы, данные к нынешнему фильму.
    fn own_files(&mut self) -> &mut Own {
        let film = self.path.clone().unwrap_or_default();
        if self.own.film != film {
            self.own = Own { film, ..Own::default() };
        }
        &mut self.own
    }

    /// Номер субтитров из этого файла; если их ещё нет в списке, добавляет.
    fn own_sub(&mut self, p: PathBuf) -> usize {
        let at = self.subs.iter().position(|s| matches!(&s.1, SubSrc::File(f) if *f == p));
        at.unwrap_or_else(|| {
            let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.subs.push((Label::named(name), SubSrc::File(p)));
            self.subs.len() - 1
        })
    }

    /// Номер дорожки из файла, который перетащили к этому видео.
    fn own_track(&mut self) -> Option<usize> {
        let p = self.own_files().sound.clone().filter(|_| ff::available())?;
        if let Some(n) = self.audios.iter().position(|a| a.file.as_ref() == Some(&p)) {
            return Some(n);
        }
        let label = Label::named(p.file_name().unwrap_or_default().to_string_lossy().into_owned());
        self.audios.push(ff::Track { file: Some(p), label, ..ff::Track::default() });
        Some(self.audios.len() - 1)
    }

    pub fn open(&mut self, p: &Path) {
        self.visit(p, true);
    }

    /// chosen: файл выбрал человек, а не листание или переход к следующему.
    fn visit(&mut self, p: &Path, chosen: bool) {
        let mut p = p.to_path_buf();
        if p.is_dir() {
            match files::siblings(&p.join("_")).into_iter().next() {
                Some(f) => p = f,
                None => return self.say(tr("folder_none")),
            }
        }
        if subs::is_subs(&p) && self.kind == Kind::Video && self.is_media() {
            // Файл субтитров бросили на идущее видео.
            let own = self.own_files();
            if !own.subs.contains(&p) {
                own.subs.push(p.clone());
            }
            own.show = Some(p.clone());
            let n = self.own_sub(p);
            self.quiet = false;
            return self.set_sub(Some(n));
        }
        self.stop();
        self.watch = Watch::default();
        self.id += 1;
        // Когда всё открылось и успокоилось, отдаём лишнее системе.
        unsafe { SetTimer(Some(self.hwnd), T_REST, 3000, None) };
        (self.info, self.tracks_asked, self.audio, self.sub) = (None, false, 0, None);
        self.audios.clear();
        self.subs.clear();
        (self.area, self.looking) = (None, false);
        self.error = None;
        if self.path.as_ref() != Some(&p) {
            self.ab = None;
        }
        // Сдвиг обычно свой у каждого файла, но у серий одного сериала одинаковый.
        if !self.path.as_ref().is_some_and(|old| *old == p || files::is_next_episode(old, &p)) {
            self.shift = [0.0; 2];
        }
        self.path = Some(p.clone());
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        self.acts.push(Act::Title(format!("{name} — Blik")));
        if !self.list.contains(&p) {
            (self.list, self.own_list) = (vec![p.clone()], false);
            let of = p.clone();
            self.spawn(move || Msg::List { list: files::siblings(&of), of });
        }
        self.kind = files::kind(&p).unwrap_or(Kind::Video);
        // Листание фото и треки альбома список не забивают, а серии нужны.
        if chosen || self.kind == Kind::Video {
            self.visited.retain(|v| *v != p);
            self.visited.push(p.clone());
        }
        self.moved = Instant::now();
        self.dirty = true;
        if self.kind == Kind::Image {
            if files::animated_still(&p) && ff::available() {
                self.photo = None;
                self.anim = true;
                self.probe();
            } else {
                self.open_photo(p);
            }
        } else {
            self.photo = None;
            self.cache.clear();
            self.open_media(p);
        }
        self.keep_awake();
        self.tick();
    }

    fn open_media(&mut self, p: PathBuf) {
        self.opened[1].0 += 1;
        self.playing = true;
        self.fade = 1.0;
        self.arm_ab();
        self.tags = Tags::default();
        self.art = None;
        let id = self.id;
        let audio = self.kind == Kind::Audio;
        if audio {
            let q = p.clone();
            self.spawn(move || Msg::Tags { id, tags: files::tags(&q) });
        }
        // Сырой DTS Windows принимает за MP3 и играет шум.
        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "dts" | "dtshd" | "thd") {
            return self.fallback();
        }
        (self.device_now, self.device_turns) = (sound::mine_id(), 0);
        let r = (|| {
            if self.ctx.is_none() {
                let early = self.early.take().and_then(|j| j.join().ok());
                self.ctx = Some(early.map_or_else(Ctx::new, |c| c.0)?);
            }
            Mf::open(self.ctx.as_mut().unwrap(), &self.g.d3d, self.hwnd, WM_MF, id, &p, audio, self.shift[0], self.device_now.as_deref())
        })();
        match r {
            Ok(m) => {
                m.set_volume(self.gain());
                m.set_rate(SPEEDS[self.rate]);
                m.play();
                self.engine = Engine::Mf(m);
            }
            Err(_) => self.fallback(),
        }
    }

    /// Windows файл не открыла: пробуем ffmpeg.
    fn fallback(&mut self) {
        self.keep_place();
        self.drop_engine();
        if !self.path.as_ref().is_some_and(|p| p.is_file()) {
            return self.fail(tr("e_missing"));
        }
        if !ff::available() {
            return self.fail(tr("e_format"));
        }
        self.probe();
    }

    fn probe(&mut self) {
        let (id, p) = (self.id, self.path.clone().unwrap());
        self.spawn(move || Msg::Probe { id, info: ff::probe(&p) });
    }

    fn fail(&mut self, s: &str) {
        self.playing = false;
        self.photo = None;
        self.error = Some(s.into());
        self.dirty = true;
        self.keep_awake();
    }

    fn request(&mut self, p: PathBuf, fit: (u32, u32)) {
        if self.pending.contains(&p) {
            return;
        }
        self.queue.retain(|q| q.0 != p);
        self.queue.push((p, fit));
        self.pump();
    }

    fn near(&self) -> Vec<PathBuf> {
        [1, -1].iter().filter_map(|d| self.neighbor(*d)).collect()
    }

    /// Нужны ли соседние фото: за время загрузки их могли отключить в настройках.
    fn wants_near(&self) -> bool {
        self.kind == Kind::Image && self.opts[set::PRELOAD] == 1
    }

    /// Запускает ожидающие фото: открытое первым, пролистанные выбрасываем.
    fn pump(&mut self) {
        let near = if self.wants_near() { self.near() } else { vec![] };
        let now = self.path.clone().filter(|_| self.kind == Kind::Image);
        self.queue.retain(|q| Some(&q.0) == now.as_ref() || near.contains(&q.0));
        self.queue.sort_by_key(|q| Some(&q.0) != now.as_ref());
        while self.pending.len() < JOBS && !self.queue.is_empty() {
            let (p, fit) = self.queue.remove(0);
            self.pending.push(p.clone());
            self.spawn(move || decode(p, fit));
        }
    }

    fn open_photo(&mut self, p: PathBuf) {
        self.loading_full = false;
        if is_svg(&p) {
            let side = unsafe { GetSystemMetrics(SM_CXSCREEN).max(GetSystemMetrics(SM_CYSCREEN)).max(1280) } as f32;
            let r = std::fs::read(&p).ok().and_then(|b| self.g.svg(&b, side).ok());
            match r {
                Some((bmp, w, h)) => self.set_photo(Photo { path: p, bmp, size: (w as f32, h as f32), orient: 1, full: true, gif: None }),
                None => self.fail(tr("e_svg")),
            }
        } else if let Some(i) = self.cache.iter().position(|c| c.0 == p) {
            let (_, img) = self.cache.remove(i);
            self.show_img(p, img);
        } else {
            // Старое фото остаётся на экране, пока не готово новое.
            self.request(p, (self.g.w, self.g.h));
        }
    }

    fn show_img(&mut self, p: PathBuf, img: Img) {
        let Ok(bmp) = self.g.bitmap(img.w, img.h, &img.data) else { return self.fail(tr("e_vram")) };
        if self.loading_full
            && let Some(ph) = self.photo.as_mut().filter(|x| x.path == p)
        {
            (ph.bmp, ph.full) = (bmp, img.is_full());
            self.loading_full = false;
            self.dirty = true;
            // Прежнюю текстуру драйвер придерживает: попросим отдать, когда всё успокоится.
            unsafe { SetTimer(Some(self.hwnd), T_REST, 1000, None) };
            // Пока фото читалось, могли приблизить ещё.
            return self.need_full();
        }
        let size = (img.ow as f32, img.oh as f32);
        let mut ph = Photo { path: p, bmp, size, orient: img.orient, full: img.is_full(), gif: None };
        if img.animated
            && let Ok(mut g) = Gif::open(&ph.path)
            && let Ok(ms) = g.step()
            && let Ok(b) = self.g.bitmap(g.w, g.h, &g.canvas)
        {
            ph.bmp = b;
            ph.size = (g.w as f32, g.h as f32);
            ph.full = true;
            ph.gif = Some(g);
            unsafe { SetTimer(Some(self.hwnd), T_GIF, ms, None) };
        }
        self.set_photo(ph);
    }

    fn set_photo(&mut self, p: Photo) {
        self.photo = Some(p);
        self.turns = 0;
        self.fit = true;
        self.view = self.fit_view();
        self.target = self.view;
        self.need_full();
        self.dirty = true;
        self.preload();
    }

    /// Соседние фото декодируются заранее, поэтому листание мгновенное.
    fn preload(&mut self) {
        let near = self.near();
        let (w, h) = (self.g.w, self.g.h);
        let k = (NEAR_PX / (w as f64 * h as f64)).sqrt().min(1.0);
        let fit = ((w as f64 * k) as u32, (h as f64 * k) as u32);
        if self.opts[set::PRELOAD] == 0 {
            return self.cache.clear();
        }
        self.cache.retain(|c| near.contains(&c.0));
        for p in near {
            if files::kind(&p) == Some(Kind::Image) && !is_svg(&p) && !files::animated_still(&p) && !self.cache.iter().any(|c| c.0 == p) {
                self.request(p, fit);
            }
        }
    }

    fn neighbor(&self, d: i32) -> Option<PathBuf> {
        let i = self.list.iter().position(|p| Some(p) == self.path.as_ref())? as i32;
        let n = self.list.len() as i32;
        (n > 1).then(|| self.list[(i + d).rem_euclid(n) as usize].clone())
    }

    fn go(&mut self, d: i32) {
        if let Some(p) = self.neighbor(d) {
            self.visit(&p, false);
        }
    }

    pub fn wake(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Img { path, img } => {
                    self.pending.retain(|p| *p != path);
                    let current = self.kind == Kind::Image && self.path.as_ref() == Some(&path);
                    match img {
                        Some(i) if current => self.show_img(path, i),
                        Some(i) => {
                            if self.wants_near() && self.near().contains(&path) {
                                if i.data.len() as f64 <= NEAR_PX * 4.04 {
                                    self.cache.push((path, i));
                                } else {
                                    // Дочитался оригинал уже пролистанного фото: берём копию поменьше.
                                    self.preload();
                                }
                            }
                        }
                        None if current && self.loading_full => self.loading_full = false,
                        None if current => self.fail(tr("e_image")),
                        None => {}
                    }
                    self.pump();
                }
                Msg::List { of, list } => {
                    if self.path.as_ref() == Some(&of) && !list.is_empty() && !self.own_list {
                        self.list = list;
                        if self.photo.is_some() {
                            self.preload();
                        }
                        self.dirty = true;
                    }
                }
                Msg::Probe { id, info } if id == self.id => match info {
                    Some(i) => {
                        if i.video && self.path.as_ref().and_then(|p| files::kind(p)) == Some(Kind::Video) {
                            // Windows увидела только звук, но это всё-таки видео.
                            self.kind = Kind::Video;
                        }
                        let at = self.place();
                        self.start_ff(i, at.unwrap_or(0.0));
                        self.say_place(at);
                    }
                    None => self.fail(tr("e_open")),
                },
                Msg::Bars { id, area } if id == self.id => {
                    self.area = Some(area);
                    self.layout_video();
                    if self.crop > 0 && !self.can_crop() {
                        self.say(tr("no_bars"));
                    }
                    self.dirty = true;
                }
                Msg::Shot { ok } => {
                    self.busy_shot = false;
                    self.say(if ok { tr("shot_ok") } else { tr("shot_bad") });
                }
                Msg::Info { id, info } if id == self.id => {
                    self.info = self.info.take().or(info);
                    self.update_stats();
                }
                Msg::Tracks { id, mute, info, files, sounds } if id == self.id => {
                    if mute && info.audio && matches!(self.engine, Engine::Mf(_)) {
                        // Звук есть, но Windows не знает его кодек (DTS, AC3...).
                        let at = self.place();
                        self.start_ff(info.clone(), at.unwrap_or(0.0));
                        self.say_place(at);
                    }
                    self.got_tracks(info, files, sounds);
                }
                Msg::Fonts { id, files } if id == self.id && !files.is_empty() => {
                    if let Some(p) = &mut self.painter {
                        p.add_fonts(&files);
                    }
                    self.font_files = files;
                    self.dirty = true;
                }
                Msg::Look { load, key, size, px } if load == self.look_load => self.got_look(key, size, px),
                // Файл уже сменили.
                Msg::Fonts { files, .. } => {
                    if let Some(d) = files.first().and_then(|f| f.parent()) {
                        let _ = std::fs::remove_dir_all(d);
                    }
                }
                Msg::Subs { load, cues, done } if load == self.sub_load => {
                    let empty = cues.is_empty();
                    if !empty {
                        self.cues = cues;
                        // Панель могла уже скрыться, и таймер субтитров ещё не запущен.
                        self.dirty = true;
                        self.tick();
                    }
                    if done && empty {
                        self.sub = None;
                        self.say(tr("e_sub"));
                    } else if done && !self.quiet {
                        let s = self.sub.and_then(|n| self.subs.get(n)).map(|s| trf("sub_is", &[&s.0]));
                        self.say(&s.unwrap_or_default());
                    }
                }
                Msg::Tags { id, tags } if id == self.id => {
                    if let Some((w, h, px)) = &tags.art {
                        let small = files::tiny(*w, *h, px);
                        self.art = self.g.bitmap(*w, *h, px).ok().zip(self.g.bitmap(12, 12, &small).ok());
                    }
                    self.tags = Tags { art: None, ..tags };
                    self.dirty = true;
                }
                _ => {}
            }
        }
    }

    fn start_ff(&mut self, i: ff::Info, at: f64) {
        // Сюда можно попасть и поверх «немого» видео Media Foundation.
        self.drop_engine();
        if !self.anim && self.by_ff != self.id {
            self.by_ff = self.id;
            self.opened[1].1 += 1;
        }
        self.has_video = i.video;
        if !i.video && self.kind == Kind::Video {
            self.kind = Kind::Audio;
        }
        let p = self.path.clone().unwrap();
        self.playing |= self.anim;
        let info = i.clone();
        let mut f = Ff::open(self.hwnd, WM_FF, self.id, &p, i, self.gain(), SPEEDS[self.rate], self.audio, self.sound_file(), self.shift[0], at);
        if !self.playing {
            f.pause();
        }
        self.engine = Engine::Ff(f);
        self.ready = true;
        self.look_for_bars();
        self.look_for_tracks(Some(info), false);
        self.dirty = true;
        self.keep_awake();
        self.tick();
    }

    // ---------- события движков ----------

    pub fn mf_event(&mut self, id: u32, ev: i32) {
        let Engine::Mf(m) = &mut self.engine else { return };
        if m.id != id {
            return;
        }
        let ev = MF_MEDIA_ENGINE_EVENT(ev);
        // После перемотки PLAYING не приходит, если играть можно сразу.
        if ev == MF_MEDIA_ENGINE_EVENT_PLAYING || ev == MF_MEDIA_ENGINE_EVENT_SEEKED {
            self.rolling = true;
        } else if [MF_MEDIA_ENGINE_EVENT_PAUSE, MF_MEDIA_ENGINE_EVENT_SEEKING, MF_MEDIA_ENGINE_EVENT_WAITING, MF_MEDIA_ENGINE_EVENT_ENDED].contains(&ev) {
            self.rolling = false;
        }
        if ev == MF_MEDIA_ENGINE_EVENT_ERROR {
            return self.fallback();
        } else if ev == MF_MEDIA_ENGINE_EVENT_RESOURCELOST {
            // Видеокарта перезапустилась, например после сна.
            return self.recover();
        } else if ev == MF_MEDIA_ENGINE_EVENT_LOADEDMETADATA {
            m.on_metadata();
            let (video, audio) = (m.has_video(), m.has_audio());
            self.ready = true;
            self.has_video = video;
            self.look_for_bars();
            if video {
                // Нет звука: вместе с дорожками проверим, вдруг он есть, но незнаком Windows.
                self.look_for_tracks(None, !audio);
            }
            let at = self.place();
            if let Some(t) = at {
                self.seek(t, false);
                self.say_place(at);
            }
            if !self.playing && let Engine::Mf(m) = &mut self.engine {
                m.pause();
            }
            if self.kind == Kind::Video && !video && ff::available() {
                // Нет картинки: возможно, Windows не знает кодек.
                let (id, p) = (self.id, self.path.clone().unwrap());
                self.spawn(move || {
                    let info = ff::probe(&p).filter(|i| i.video || (i.audio && !audio));
                    Msg::Probe { id: if info.is_some() { id } else { 0 }, info }
                });
            }
            if self.kind == Kind::Video && !video {
                self.kind = Kind::Audio;
            }
            self.attach();
            self.ask_info();
            self.keep_awake();
        } else if ev == MF_MEDIA_ENGINE_EVENT_FORMATCHANGE || ev == MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY {
            m.on_metadata();
            self.attach();
        } else if ev == MF_MEDIA_ENGINE_EVENT_SEEKED {
            self.seek_to = None;
            if let Some((t, fast)) = self.seek_wait.take() {
                self.seek(t, fast);
            } else if self.ext.is_some() && self.drag != Some(Drag::Seek) {
                self.cue_sound();
            }
        } else if ev == MF_MEDIA_ENGINE_EVENT_ENDED {
            self.on_end();
        }
        self.sync_sound();
        self.dirty = true;
        self.tick();
    }

    pub fn ff_event(&mut self, id: u32, ev: usize) {
        if ev == ff::EV_SOUND && sound::news() {
            self.say(tr("dev_bad"));
        }
        if id & EXT != 0 {
            if ev == ff::EV_SOUND && self.ext.as_ref().is_some_and(|e| e.id == id) {
                self.cue_sound();
            }
            return;
        }
        let Engine::Ff(f) = &mut self.engine else { return };
        if f.id != id {
            return;
        }
        if ev == ff::EV_FRAME {
            let (w, h) = (f.info.w, f.info.h);
            let (g, frame) = (&self.g, &mut self.frame);
            f.with_frame(|px| match frame {
                Some(b) => unsafe {
                    let _ = b.CopyFromMemory(None, px.as_ptr() as _, w * 4);
                },
                None => *frame = g.bitmap(w, h, px).ok(),
            });
        } else if ev == ff::EV_SOUND {
            if !f.ended {
                f.seek(f.pos());
            }
        } else {
            f.ended = true;
            self.on_end();
        }
        self.dirty = true;
    }

    fn on_end(&mut self) {
        self.ended = true;
        if self.sleep == set::SLEEP_END && !self.anim {
            self.sleep = 0;
            self.rest();
            self.say(tr("sl_ended"));
        } else if let Some((a, Some(_))) = self.ab.filter(|_| self.ab_in) {
            self.jump(a);
            self.play();
        } else if self.looped || self.anim {
            self.play();
        } else if self.own_list
            && let Some(i) = self.list.iter().position(|p| Some(p) == self.path.as_ref())
            && let Some(n) = self.list[i + 1..].iter().find(|p| files::kind(p) != Some(Kind::Image) && p.is_file()).cloned()
        {
            self.visit(&n, false);
        } else if self.kind == Kind::Audio
            && let Some(i) = self.list.iter().position(|p| Some(p) == self.path.as_ref())
            && let Some(n) = self.list[i + 1..].iter().find(|p| files::kind(p) == Some(Kind::Audio)).cloned()
        {
            self.visit(&n, false);
        } else if self.kind == Kind::Video
            && self.opts[set::NEXT] == 1
            && self.duration() >= LONG
            && let (Some(cur), Some(n)) = (self.path.clone(), self.next_video())
            && files::is_next_episode(&cur, &n)
        {
            self.open(&n);
            self.say(tr("next_ep"));
        } else {
            self.rest();
        }
    }

    /// Файл доиграл, дальше ничего нет.
    fn rest(&mut self) {
        self.playing = false;
        self.moved = Instant::now();
        self.keep_awake();
    }

    // ---------- повтор фрагмента и таймер сна ----------

    /// Перематывает сама программа: кнопки ради этого не показываем.
    fn jump(&mut self, t: f64) {
        let moved = self.moved;
        self.seek(t, false);
        self.moved = moved;
    }

    /// Первый раз отмечает начало фрагмента, второй конец, третий выключает повтор.
    fn mark_ab(&mut self) {
        if !self.ready || self.duration() <= 0.0 {
            return;
        }
        let t = self.pos();
        match self.ab {
            None => {
                self.ab = Some((t, None));
                self.say(&self.with_keys(&trf("ab_a", &[&files::time(t)])));
            }
            Some((a, None)) if (t - a).abs() < 0.5 => self.say(tr("ab_short")),
            Some((a, None)) => {
                let (a, b) = (a.min(t), a.max(t));
                self.ab = Some((a, Some(b)));
                self.jump(a);
                self.say(&self.with_keys(&trf("ab_on", &[&files::time(a), &files::time(b)])));
            }
            Some(_) => {
                self.ab = None;
                self.say(tr("ab_off"));
            }
        }
        self.dirty = true;
    }

    /// Просыпаемся к концу фрагмента, но не реже четырёх раз в секунду: могут перемотать.
    /// Таймер нужен, только пока видео идёт к концу фрагмента. Дальше этого места он
    /// просыпался бы зря; когда вернутся назад, его снова заведёт seek.
    fn arm_ab(&self) {
        if let Some((_, Some(b))) = self.ab.filter(|_| self.playing && self.ab_in) {
            let left = if self.seek_to.is_some() || !self.ready { 0.05 } else { (b - self.pos()) / SPEEDS[self.rate] };
            unsafe { SetTimer(Some(self.hwnd), T_AB, (left * 1000.0).clamp(10.0, 250.0) as u32, None) };
        }
    }

    fn check_ab(&mut self) {
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_AB);
        }
        let Some((a, Some(b))) = self.ab.filter(|_| self.playing && self.ab_in) else { return };
        if self.ready
            && self.seek_to.is_none()
            && self.pos() >= b
        {
            return self.jump(a);
        }
        self.arm_ab();
    }

    fn set_sleep(&mut self, n: usize) {
        self.sleep = n;
        self.sleep_at = set::SLEEP_MIN.get(n.wrapping_sub(1)).map(|m| Instant::now() + Duration::from_secs(m * 60));
        self.fade_to(1.0);
        self.arm_sleep();
        let s = match n {
            0 => tr("sl_off").into(),
            set::SLEEP_END => tr("sl_end").into(),
            _ => trf("sl_on", &[&self.adjust_text(set::SLEEP)]),
        };
        self.say(&s);
    }

    /// Сколько минут осталось до паузы.
    pub fn sleep_left(&self) -> Option<u64> {
        self.sleep_at.map(|at| at.saturating_duration_since(Instant::now()).as_secs_f32()).map(|s| (s / 60.0).ceil() as u64)
    }

    fn fade_to(&mut self, k: f32) {
        if k != self.fade {
            self.fade = k;
            self.push_volume();
        }
    }

    fn arm_sleep(&self) {
        unsafe {
            if let Some(at) = self.sleep_at {
                let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
                SetTimer(Some(self.hwnd), T_SLEEP, ((left - FADE) * 1000.0).max(150.0) as u32, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), T_SLEEP);
            }
        }
    }

    fn check_sleep(&mut self) {
        let Some(at) = self.sleep_at else { return self.arm_sleep() };
        let left = at.saturating_duration_since(Instant::now()).as_secs_f32();
        if left > 0.0 {
            if left < FADE && self.fade == 1.0 && self.playing {
                self.say(&self.with_keys(tr("sl_soon")));
            }
            self.fade_to((left / FADE).min(1.0));
            return self.arm_sleep();
        }
        (self.sleep, self.sleep_at) = (0, None);
        self.arm_sleep();
        if self.playing && self.is_media() {
            // Громкость вернёт play(): остаток звука в буфере не должен грянуть.
            let moved = self.moved;
            self.toggle();
            self.moved = moved;
            self.remember_place();
            self.say(tr("sl_done"));
        } else {
            self.fade_to(1.0);
        }
    }

    fn next_video(&self) -> Option<PathBuf> {
        let i = self.list.iter().position(|p| Some(p) == self.path.as_ref())?;
        self.list[i + 1..].iter().find(|p| files::kind(p) == Some(Kind::Video)).cloned()
    }

    // ---------- место в фильме ----------

    fn remember_place(&self) {
        let (Some(p), d) = (&self.path, self.duration()) else { return };
        if self.kind != Kind::Video || !self.ready || d < LONG || self.opts[set::RESUME] == 0 {
            return;
        }
        // Начало и титры не считаются.
        let t = self.pos();
        files::set_resume(p, (!self.ended && t > 30.0 && t < d - (d * 0.05).clamp(20.0, 300.0)).then_some(t));
    }

    fn place(&mut self) -> Option<f64> {
        if let Some((p, t, on)) = self.back.take()
            && self.path.as_ref() == Some(&p)
        {
            self.playing &= on;
            return Some(t);
        }
        if self.kind == Kind::Video && self.opts[set::RESUME] == 1 { files::resume_at(self.path.as_ref()?) } else { None }
    }

    /// Запоминает место перед пересозданием движка.
    fn keep_place(&mut self) {
        let t = self.pos();
        if self.ready && self.is_media() && !self.ended && t > 0.5 {
            self.back = self.path.clone().map(|p| (p, t, self.playing));
        }
    }

    fn say_place(&mut self, t: Option<f64>) {
        if let Some(t) = t {
            self.say(&self.with_keys(&trf("resumed", &[&files::time(t)])));
        }
    }

    // ---------- озвучка и субтитры ----------

    /// info: сведения о файле, если их уже прочитали; второй раз ffprobe не запускаем.
    fn look_for_tracks(&mut self, info: Option<ff::Info>, mute: bool) {
        if self.tracks_asked || self.kind != Kind::Video {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        self.tracks_asked = true;
        let id = self.id;
        self.spawn(move || Msg::Tracks { id, mute, info: info.or_else(|| ff::probe(&p)).unwrap_or_default(), files: subs::near(&p), sounds: subs::beside(&p, |p| files::kind(p) == Some(Kind::Audio)) });
    }

    /// Файл нынешней дорожки, если она внешняя.
    fn sound_file(&self) -> Option<PathBuf> {
        self.audios.get(self.audio)?.file.clone()
    }

    /// Запускает внешнюю дорожку с места, где сейчас видео, или убирает её.
    fn cue_sound(&mut self) {
        let (g, rate, d) = (self.gain(), SPEEDS[self.rate], self.shift[0]);
        let file = self.sound_file();
        let Engine::Mf(m) = &self.engine else { return self.ext = None };
        let t = m.pos();
        self.ext = match (self.ext.take(), file) {
            (_, None) => None,
            (Some(mut e), Some(f)) if e.path() == f => {
                e.tune(rate, d);
                e.seek(t);
                Some(e)
            }
            (_, Some(f)) => {
                unsafe { SetTimer(Some(self.hwnd), T_SOUND, 500, None) };
                Some(Ff::sound(self.hwnd, WM_FF, self.id | EXT, &f, g, rate, d, self.lead.clone(), t))
            }
        };
        self.push_volume();
        self.sync_sound();
    }

    /// Сообщает внешней дорожке, где видео и идёт ли оно.
    fn sync_sound(&mut self) {
        if self.ext.is_some() && let Engine::Mf(m) = &self.engine {
            let run = self.playing && self.rolling && !self.ended && self.seek_to.is_none() && !m.seeking();
            self.lead.lock().unwrap().follow(m.pos(), run, SPEEDS[self.rate]);
        }
    }

    fn got_tracks(&mut self, info: ff::Info, files: Vec<(PathBuf, Label)>, sounds: Vec<(PathBuf, Label)>) {
        if let Engine::Mf(m) = &self.engine {
            self.audio = m.audio_now().unwrap_or(0);
            self.inner = self.audio;
        }
        self.audios = info.audios.clone();
        if ff::available() {
            self.audios.extend(sounds.into_iter().map(|(p, label)| ff::Track { file: Some(p), label, ..ff::Track::default() }));
        }
        let own = self.own_track().filter(|_| self.own.play);
        // В самом видео звука нет, а рядом он лежит.
        let only = (!info.audio && !self.audios.is_empty()).then_some(0);
        self.subs = files.into_iter().map(|(p, l)| (l, SubSrc::File(p))).collect();
        self.subs.extend(info.subs.iter().enumerate().filter(|t| !t.1.is_picture()).map(|(n, t)| (t.label.clone(), SubSrc::Inner(n))));
        self.info = Some(info);
        self.quiet = true;
        let want = self.want_audio.as_ref().and_then(|w| self.audios.iter().position(|a| a.label == *w)).or_else(|| self.audio_by_lang()).or(only);
        let want = own.or(want);
        // Windows иногда включает не ту дорожку, что помечена в файле основной.
        let main = || self.audios.iter().position(|a| a.main).filter(|n| self.easy(*n));
        if let Some(n) = want.or_else(main)
            && (n != self.audio || self.audios[n].file.is_some())
        {
            self.set_audio(n);
        }
        for p in self.own_files().subs.clone() {
            self.own_sub(p);
        }
        let show = self.own.show.clone().map(|p| self.own_sub(p));
        // Файл рядом с видео включается сам, вшитые только по выбору.
        let n = match &self.want_sub {
            _ if show.is_some() => show,
            Some(None) => None,
            Some(Some(w)) => self.subs.iter().position(|s| s.0 == *w),
            None => self.auto_sub(),
        };
        if n.is_some() {
            self.set_sub(n);
        }
        self.dirty = true;
    }

    /// Знает ли Windows кодек дорожки наверняка; остальные надёжнее отдать ffmpeg.
    fn easy(&self, n: usize) -> bool {
        let codec = |n: usize| self.audios.get(n).map_or("", |a| a.codec.as_str());
        codec(n) == codec(self.inner) || matches!(codec(n), "aac" | "mp3" | "flac" | "opus" | "alac")
    }

    fn set_audio(&mut self, n: usize) {
        let Some(t) = self.audios.get(n) else { return };
        let (label, easy, file) = (t.label.clone(), self.easy(n), t.file.clone());
        let inside = self.audios.iter().filter(|a| a.file.is_none()).count();
        let at = self.pos();
        self.audio = n;
        let done = match &mut self.engine {
            Engine::Mf(_) if file.is_some() => true,
            Engine::Mf(m) => {
                let ok = n == self.inner || (easy && m.select_audio(n, inside));
                if ok {
                    self.inner = n;
                }
                ok
            }
            Engine::Ff(f) => {
                f.set_track(n, file);
                true
            }
            Engine::None => true,
        };
        if done && (self.ext.is_some() || self.audios[n].file.is_some()) {
            self.cue_sound();
        }
        if !done && let Some(i) = self.info.clone() {
            self.start_ff(i, at);
        }
        if !self.quiet {
            self.say(&trf("audio_is", &[&label]));
        }
    }

    fn set_sub(&mut self, n: Option<usize>) {
        self.sub_job.cancel();
        self.sub_job = ff::Job::default();
        self.sub_load += 1;
        self.cues = Lines::default();
        self.painter = None;
        self.sub = n;
        let Some((_, src)) = n.and_then(|n| self.subs.get(n)) else {
            return self.say(tr("subs_off"));
        };
        let (p, inner) = match src {
            SubSrc::File(p) => (p.clone(), None),
            SubSrc::Inner(k) => (self.path.clone().unwrap_or_default(), Some(*k)),
        };
        let (load, job, tx, hwnd) = (self.sub_load, self.sub_job.clone(), self.tx.clone(), self.hwnd.0 as isize);
        let ass = match inner {
            Some(k) => self.info.as_ref().and_then(|i| i.subs.get(k)).is_some_and(|t| matches!(t.codec.as_str(), "ass" | "ssa")),
            None => p.extension().is_some_and(|e| e.eq_ignore_ascii_case("ass") || e.eq_ignore_ascii_case("ssa")),
        };
        let fonts = self.info.as_ref().map_or(vec![], |i| i.fonts.clone());
        if ass && !fonts.is_empty() && !std::mem::replace(&mut self.fonts_asked, true) {
            let (id, p, job) = (self.id, self.path.clone().unwrap_or_default(), self.font_job.clone());
            self.spawn(move || {
                sweep_fonts();
                Msg::Fonts { id, files: ff::fonts(&p, &fonts, &font_dir(id), &job) }
            });
        }
        self.spawn(move || {
            let more = |s: &str| unsafe {
                let _ = tx.send(Msg::Subs { load, cues: Lines::parse(s.into()), done: false });
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_WAKE, WPARAM(0), LPARAM(0));
            };
            let text = match inner {
                Some(k) => ff::subtitles(&p, k, ass, &job, more),
                None if std::fs::metadata(&p).is_ok_and(|m| m.len() > ff::SUB_ROOM) => None,
                None => std::fs::read(&p).ok().map(|b| subs::decode(&b)),
            };
            Msg::Subs { load, cues: text.map(Lines::parse).unwrap_or_default(), done: true }
        });
        if !self.quiet {
            self.say(tr("subs_load"));
        }
    }

    fn pick(&mut self, it: Item) {
        self.quiet = false;
        if let Item::Do(c) = it {
            return self.run(c);
        }
        match it {
            Item::Head(_) | Item::Do(_) | Item::Step(_) => {}
            Item::ListHead => {}
            Item::Device(n) => self.set_device(n),
            Item::File(n) => {
                if let Some(p) = self.list.get(n).cloned().filter(|p| Some(p) != self.path.as_ref()) {
                    // Над видео список мешает, а под музыкой удобен.
                    self.menu = files::kind(&p) == Some(Kind::Audio);
                    self.visit(&p, false);
                }
            }
            Item::Recent(n) => self.open_recent(n),
            Item::Audio(n) => {
                self.own.play = false;
                self.want_audio = self.audios.get(n).map(|a| a.label.clone());
                if n != self.audio {
                    self.set_audio(n);
                }
            }
            Item::NoSubs => {
                self.own.show = None;
                self.want_sub = Some(None);
                self.set_sub(None);
            }
            Item::Sub(n) => {
                self.own.show = None;
                self.want_sub = self.subs.get(n).map(|s| Some(s.0.clone()));
                self.set_sub(Some(n));
            }
        }
    }

    // ---------- сдвиг звука и субтитров ----------

    /// d: -1 раньше, 1 позже, 0 убрать сдвиг.
    fn set_shift(&mut self, k: usize, d: f64) {
        if !self.has_video || self.anim || (k == 1 && self.sub.is_none()) {
            return;
        }
        let (step, max) = [(0.05, 5.0), (0.1, 60.0)][k];
        let v = if d == 0.0 { 0.0 } else { (((self.shift[k] / step).round() + d) * step).clamp(-max, max) };
        self.shift[k] = v;
        if k == 0 {
            // Звук перезапускается, поэтому ждём, пока закончат нажимать.
            unsafe { SetTimer(Some(self.hwnd), T_SHIFT, 250, None) };
        }
        let what = [tr("sound"), tr("subs")][k];
        let s = match v {
            v if v.abs() < 0.001 => trf("sh_none", &[&what]),
            v => trf(if v > 0.0 { "sh_later" } else { "sh_sooner" }, &[&what, &trf("sec", &[&seconds(v.abs())])]),
        };
        self.say(&s);
    }

    fn apply_shift(&mut self) {
        let d = self.shift[0];
        match &mut self.engine {
            Engine::Mf(_) if self.ext.is_some() => self.cue_sound(),
            Engine::Mf(m) => m.set_delay(d),
            Engine::Ff(f) => f.set_delay(d),
            Engine::None => {}
        }
    }

    // ---------- главы ----------

    pub fn chapters(&self) -> &[(f64, String)] {
        self.info.as_ref().filter(|_| self.is_media()).map_or(&[], |i| &i.chapters)
    }

    /// Глава, в которую попадает момент t.
    pub fn chapter_at(&self, t: f64) -> Option<usize> {
        self.chapters().iter().rposition(|c| c.0 <= t)
    }

    pub fn chapter_name(&self, n: usize) -> String {
        match self.chapters()[n].1.as_str() {
            "" => trf("chapter", &[&(n + 1)]),
            s => s.into(),
        }
    }

    fn go_chapter(&mut self, d: i32) {
        let all = self.chapters();
        if all.is_empty() {
            if self.is_media() {
                self.say(tr("no_chap"));
            }
            return;
        }
        // После перемотки позиция бывает на долю кадра раньше начала главы.
        let t = self.pos() + 0.1;
        let n = if d > 0 {
            all.iter().position(|c| c.0 > t)
        } else {
            // В начале главы идём к предыдущей, дальше сначала возвращаемся к началу этой.
            Some(all.iter().rposition(|c| c.0 <= t - 3.0).unwrap_or(0))
        };
        let Some(n) = n else { return self.say(tr("last_chap")) };
        let (at, s) = (all[n].0, format!("{}  ·  {}", trf("of", &[&(n + 1), &all.len()]), self.chapter_name(n)));
        self.seek(at, false);
        self.say(&s);
    }

    // ---------- статистика ----------

    fn toggle_stats(&mut self) {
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
    fn ask_info(&mut self) {
        if self.stats.is_some() && self.info.is_none() && self.kind == Kind::Audio && ff::available() {
            let (id, p) = (self.id, self.path.clone().unwrap());
            self.spawn(move || Msg::Info { id, info: ff::probe(&p) });
        }
    }

    /// Считает, насколько видеодекодер был занят этим файлом с прошлого раза.
    fn watch_decoder(&mut self, own: HANDLE) {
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
    fn decoding(&self) -> Decoding {
        match &self.engine {
            // Тут знаем точно: сами запускали ffmpeg без видеокарты.
            Engine::Ff(f) if !f.hardware() => Decoding::Cpu,
            _ => self.watch.state(),
        }
    }

    fn update_stats(&mut self) {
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
        let size = self.path.as_ref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        let len = |b: u64| if b >= 1 << 30 { trf("gb", &[&format!("{:.2}", b as f64 / 1073741824.0)]) } else { trf("mb", &[&format!("{:.1}", b as f64 / 1048576.0)]) };
        if self.is_media() {
            v.push((tr("st_engine"), if matches!(self.engine, Engine::Mf(_)) { "Windows (Media Foundation)" } else { "FFmpeg" }.into()));
            if self.has_video {
                let full = match (&self.engine, &self.info) {
                    (Engine::Mf(m), _) if m.size.0 > 0 => m.size,
                    (_, Some(i)) => i.full,
                    _ => (0, 0),
                };
                let mut s = format!("{}×{}", full.0, full.1);
                if let Some(i) = self.info.as_ref().filter(|i| i.video) {
                    s = format!("{}  ·  {s}  ·  {}", codec(&i.codec), rate(i.full_fps));
                }
                v.push((tr("st_video"), s));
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
            if let Some(a) = self.audios.get(self.audio).filter(|a| a.file.is_some()) {
                v.push((tr("sound"), format!("{}  ·  {}", tr("ext_file"), a.label)));
            } else if let Some(a) = self.info.as_ref().and_then(|i| i.audios.get(self.audio)) {
                v.push((tr("sound"), format!("{}  ·  {}", codec(&a.codec), a.label)));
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
        let [a, b] = self.opened;
        let (all, by) = (a.0 + b.0, a.1 + b.1);
        if all > 0 {
            v.push(("FFmpeg", trf("ff_used", &[&by, &all])));
        }
        let sums = [tr("st_file"), tr("st_photo"), tr("st_video"), tr("st_out")];
        for s in v.iter_mut().filter(|s| sums.contains(&s.0)) {
            s.1 = lang::dec(&s.1);
        }
        self.stats = Some(v);
    }

    // ---------- меню по правой кнопке ----------

    pub fn menu_key(&mut self) {
        self.right_click((self.g.w / 2) as i32, (self.g.h / 3) as i32);
    }

    pub fn right_click(&mut self, x: i32, y: i32) {
        if self.picking.is_some() || self.settings.is_some() || self.drag.is_some() {
            return;
        }
        self.ask = None;
        self.mouse = self.dip(x, y);
        (self.menu, self.page, self.menu_at, self.scroll) = (true, Page::Quick, Some(self.mouse), 0);
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.poke();
        self.dirty = true;
    }

    fn run(&mut self, c: Cmd) {
        match c {
            Cmd::Settings => return self.open_settings(self.settings.unwrap_or(0)),
            Cmd::Recent => return self.show_page(Page::Recent),
            Cmd::Goto => return self.open_ask(),
            Cmd::Ab => return self.mark_ab(),
            Cmd::Sound => return self.show_page(Page::Sound),
            Cmd::Loop => {
                self.looped = !self.looped;
                return self.say(if self.looped { tr("loop_on") } else { tr("loop_off") });
            }
            Cmd::Top => {
                self.top = !self.top;
                self.acts.push(Act::Top(self.top));
                return self.say(if self.top { tr("top") } else { tr("top_off") });
            }
            _ => {}
        }
        let Some(p) = self.path.clone() else { return };
        match c {
            Cmd::Shot => self.save_shot(p),
            Cmd::Reveal => self.acts.push(Act::Reveal(p)),
            Cmd::Delete => {
                // После последнего файла показываем предыдущий.
                let i = self.list.iter().position(|x| *x == p);
                let next = i.and_then(|i| self.list.get(i + 1).or_else(|| self.list.get(i.checked_sub(1)?))).cloned();
                // Файл надо отпустить, иначе Windows его не удалит.
                self.stop();
                self.id += 1;
                self.path = None;
                self.photo = None;
                self.error = None;
                self.playing = false;
                self.keep_awake();
                files::drop_recent(&p);
                self.visited.retain(|v| *v != p);
                self.load_recent();
                self.acts.push(Act::Recycle { path: p, next });
                self.dirty = true;
            }
            _ => {}
        }
    }

    fn open_ask(&mut self) {
        if self.is_media() && self.duration() > 0.0 {
            self.menu = false;
            self.toast = None;
            self.ask = Some(String::new());
            self.poke();
        }
    }

    /// Клавиши, пока набирают время; остальные в это время не действуют.
    fn ask_key(&mut self, k: VIRTUAL_KEY, repeat: bool) {
        let Some(s) = &mut self.ask else { return };
        match k.0 {
            n @ (0x30..=0x39 | 0x60..=0x69) if s.len() < 6 => {
                // Нули впереди ничего не значат.
                let c = (b'0' + (n & 0xf) as u8) as char;
                if !(s.is_empty() && c == '0') {
                    s.push(c);
                }
            }
            n if n == VK_BACK.0 => {
                s.pop();
            }
            n if n == VK_ESCAPE.0 => self.ask = None,
            n if n == VK_RETURN.0 && !repeat => {
                let t = files::typed_time(s);
                // Дальше конца идти некуда: пусть поправят.
                if t <= self.duration() {
                    self.ask = None;
                    self.seek(t, false);
                }
            }
            _ => {}
        }
        self.poke();
    }

    fn load_devices(&mut self) {
        let mut v = sound::list();
        let main = sound::default_id().and_then(|id| v.iter().find(|d| d.0 == id)).map(|d| format!("  ·  {}", d.1));
        if let Some((id, name)) = sound::chosen()
            && !v.iter().any(|d| d.0 == id)
        {
            v.push((id, trf("off_dev", &[&name])));
        }
        v.insert(0, (String::new(), format!("{}{}", tr("dev_win"), main.unwrap_or_default())));
        self.devices = v;
    }

    /// Какая строка в списке устройств выбрана.
    pub fn device_at(&self) -> usize {
        let Some((id, _)) = sound::chosen() else { return 0 };
        self.devices.iter().position(|d| d.0 == id).unwrap_or(0)
    }

    fn set_device(&mut self, n: usize) {
        let Some(d) = self.devices.get(n).cloned() else { return };
        // «Не подключено» только для глаз, в файл пишем настоящее имя.
        let old = sound::chosen().filter(|c| c.0 == d.0);
        let d = if n == 0 { None } else { old.or(Some(d)) };
        let mut c = Config::load();
        c.device = d.clone();
        c.save();
        sound::choose(d);
        self.device_changed();
        let on = sound::mine_id().is_some();
        self.say(&match sound::chosen() {
            None => trf("dev_is", &[&tr("dev_win")]),
            Some(d) if on => trf("dev_is", &[&d.1]),
            Some(d) => trf("dev_gone", &[&d.1]),
        });
    }

    /// Выбрали другое устройство, либо выбранное подключили или отключили.
    pub fn device_changed(&mut self) {
        // Звуковой поток ffmpeg следит за выбором сам. А Media Foundation «как в Windows»
        // обратно не умеет: до следующего файла ведём её за системным устройством сами.
        let now = sound::mine_id().or_else(|| self.device_now.as_ref().and_then(|_| sound::default_id()));
        if let Engine::Mf(m) = &self.engine
            && now != self.device_now
            && let Some(id) = &now
        {
            if self.has_video && self.device_turns >= 3 {
                // Каждая смена на ходу стоит Windows около 20 МБ до закрытия файла:
                // открываем его заново на том же месте.
                self.keep_place();
                if let Some(p) = self.path.clone() {
                    self.visit(&p, false);
                }
            } else {
                m.set_device(id);
                self.device_now = now;
                self.device_turns += 1;
            }
        }
        let any = sound::chosen().is_some() || self.device_now.is_some();
        if any != self.device_watch.is_some() {
            self.device_watch = if any { sound::Watch::new(self.hwnd, WM_SOUND) } else { None };
        }
        if self.menu && self.page == Page::Sound {
            self.load_devices();
            self.dirty = true;
        }
    }

    /// Показывает список вместо меню или убирает его.
    fn show_page(&mut self, p: Page) {
        if self.menu && self.page == p {
            self.menu = false;
        } else {
            if !self.menu {
                self.menu_at = None;
            }
            (self.menu, self.page, self.scroll) = (true, p, 0);
            if p == Page::List {
                // Нынешний файл сразу на виду.
                let (now, fit) = (self.list.iter().position(|x| Some(x) == self.path.as_ref()).unwrap_or(0) + 1, self.rows_fit());
                self.scroll = now.saturating_sub(fit / 2).min((self.list.len() + 1).saturating_sub(fit));
            }
            if p == Page::Sound {
                self.load_devices();
            }
            if p == Page::Recent {
                self.load_recent();
                if self.items().is_empty() {
                    self.menu = false;
                    self.say(tr("recent_none"));
                }
            }
        }
        self.hover = self.hit(self.mouse.0, self.mouse.1);
        self.poke();
    }

    // ---------- настройки ----------

    pub fn open_settings(&mut self, tab: u8) {
        (self.menu, self.ask) = (false, None);
        (self.settings, self.scroll, self.sure) = (Some(tab), 0, None);
        self.grab = None;
        self.note.clear();
        self.toast = None;
        if TABS[tab as usize].lines.contains(&Line::Device) {
            self.load_devices();
        }
        if tab == set::LANGUAGE {
            // Нынешний язык сразу на виду.
            let fit = self.lines_fit();
            self.scroll = (self.lang + 1).saturating_sub(fit);
        }
        self.poke();
    }

    /// Меняет настройку, сразу применяет и записывает в файл.
    fn set_opt(&mut self, i: usize, v: u8) {
        self.opts[i] = v;
        let mut c = Config::load();
        c.opts = self.opts;
        c.save();
        self.apply_opt(i);
        self.dirty = true;
    }

    fn apply_opt(&mut self, i: usize) {
        match i {
            set::CROP => self.set_crop(self.opts[i]),
            // Не через set_volume: она включает звук, выключенный клавишей M.
            set::BOOST if self.opts[i] == 0 && self.volume > 1.0 => {
                self.volume = 1.0;
                self.apply_volume();
            }
            set::LANG => {
                self.want_audio = None;
                if let Some(n) = self.audio_by_lang()
                    && n != self.audio
                {
                    self.set_audio(n);
                }
            }
            set::SUBS => {
                self.want_sub = None;
                let n = self.auto_sub();
                if n != self.sub {
                    self.set_sub(n);
                }
            }
            set::PRELOAD if self.photo.is_some() => self.preload(),
            set::PREVIEW if self.opts[i] == 0 => self.drop_look(),
            set::RECENT => {
                if self.opts[i] == 0 {
                    self.visited.clear();
                    files::forget_recent();
                }
                self.load_recent();
            }
            _ => {}
        }
    }

    fn do_job(&mut self, j: Job) {
        // Необратимое просит второй щелчок.
        if j != Job::Assoc && self.sure != Some(j) {
            self.sure = Some(j);
            return;
        }
        self.sure = None;
        match j {
            Job::Assoc => self.acts.push(Act::Register),
            Job::Forget => {
                self.visited.clear();
                files::forget();
                self.load_recent();
            }
            Job::Keys => {
                self.keys = keys::defaults();
                self.save_keys();
            }
            Job::Reset => {
                let old = std::mem::replace(&mut self.opts, set::defaults());
                let mut c = Config::load();
                c.opts = self.opts;
                c.save();
                self.load_devices();
                self.set_device(0);
                (0..old.len()).filter(|i| old[*i] != set::OPTS[*i].def).for_each(|i| self.apply_opt(i));
            }
        }
    }

    pub fn line(&self, n: u8) -> Option<Line> {
        TABS[self.settings? as usize].lines.get(n as usize).copied()
    }

    /// d: стрелка в строке; 0: щелчок по самой строке.
    fn set_line(&mut self, n: u8, d: i32) {
        let Some(l) = self.line(n) else { return };
        if !matches!(l, Line::Do(_)) {
            self.sure = None;
        }
        match l {
            Line::Opt(i) => {
                let step = if d == 0 { 1 } else { d };
                self.set_opt(i, (self.opts[i] as i32 + step).rem_euclid(set::OPTS[i].count() as i32) as u8);
            }
            Line::Now(k) => self.adjust(k, d),
            Line::Device => {
                let (n, step) = (self.devices.len().max(1) as i32, if d == 0 { 1 } else { d });
                self.set_device((self.device_at() as i32 + step).rem_euclid(n) as usize);
            }
            Line::Loop if self.is_media() => self.run(Cmd::Loop),
            Line::Top => self.run(Cmd::Top),
            Line::Stats => self.toggle_stats(),
            Line::Do(j) => self.do_job(j),
            Line::Lang(i) => self.set_lang(i as usize),
            Line::Bind(i) => {
                self.grab = Some(i as usize);
                self.note.clear();
            }
            _ => {}
        }
    }

    /// Меняет язык надписей: 0 как в Windows.
    fn set_lang(&mut self, n: usize) {
        let tag = if n == 0 { "" } else { lang::ALL[n - 1].tag };
        let mut c = Config::load();
        c.lang = tag.into();
        c.save();
        lang::set(tag);
        self.lang = n;
        self.note.clear();
        self.g.relang();
        self.load_devices();
        self.load_recent();
        self.dirty = true;
    }

    /// Самый первый запуск: сначала спрашиваем язык, файлы подождут.
    pub fn welcome(&mut self, files: Vec<PathBuf>) {
        (self.picking, self.held) = (Some(lang::system()), files);
        self.dirty = true;
    }

    fn pick_key(&mut self, n: usize, k: VIRTUAL_KEY, repeat: bool) {
        let (all, half) = (lang::ALL.len(), lang::ALL.len().div_ceil(2));
        let to = match k {
            VK_RETURN | VK_SPACE if !repeat => return self.pick_lang(n),
            VK_UP => n.checked_sub(1),
            VK_DOWN => Some(n + 1),
            VK_LEFT => n.checked_sub(half),
            VK_RIGHT => Some(n + half),
            _ => None,
        };
        if let Some(to) = to.filter(|t| *t < all) {
            self.picking = Some(to);
            self.dirty = true;
        }
    }

    fn pick_lang(&mut self, n: usize) {
        self.picking = None;
        self.set_lang(n + 1);
        let v = std::mem::take(&mut self.held);
        if !v.is_empty() {
            self.open_many(v);
        }
    }

    /// Имеет ли смысл менять это прямо сейчас.
    pub fn can_adjust(&self, k: u8) -> bool {
        match k {
            set::SOUND_SHIFT => self.has_video && self.is_media() && !self.anim,
            set::SUB_SHIFT => self.has_video && self.is_media() && self.sub.is_some(),
            set::SPEED => self.is_media(),
            set::SLEEP => self.is_media() && !self.anim,
            _ => true,
        }
    }

    /// d: -1 меньше, 1 больше, 0 вернуть как было.
    fn adjust(&mut self, k: u8, d: i32) {
        if !self.can_adjust(k) {
            return;
        }
        let step = |v: usize, def: usize, n: usize| if d == 0 { def } else { (v as i32 + d).clamp(0, n as i32 - 1) as usize };
        match k {
            set::SPEED => self.set_rate(step(self.rate, 2, SPEEDS.len())),
            set::SLEEP => self.set_sleep(step(self.sleep, 0, set::SLEEP_END + 1)),
            set::SIZE => self.set_opt(set::SUB_SIZE, step(self.opts[set::SUB_SIZE] as usize, 1, set::SUB_SCALE.len()) as u8),
            _ => self.set_shift(k as usize, d as f64),
        }
    }

    pub fn adjust_text(&self, k: u8) -> String {
        match k {
            set::SPEED => lang::dec(&format!("{}×", SPEEDS[self.rate])),
            set::SLEEP if self.sleep == set::SLEEP_END => tr("at_end").into(),
            set::SLEEP => self.sleep_left().map_or(tr("off").into(), |m| trf("min", &[&m])),
            set::SIZE => set::value(set::OPTS[set::SUB_SIZE].vals[self.opts[set::SUB_SIZE] as usize]),
            _ => match self.shift[k as usize] {
                v if v.abs() < 0.001 => trf("sec", &[&0]),
                v => trf("sec", &[&format!("{}{}", if v > 0.0 { "+" } else { "−" }, seconds(v.abs()))]),
            },
        }
    }

    fn audio_by_lang(&self) -> Option<usize> {
        let l = set::OPTS[set::LANG].vals[self.opts[set::LANG] as usize];
        let l = lang::track_no(l.strip_prefix('@')?)?;
        // Если такая уже играет, другую с тем же языком не ищем.
        let fits = |a: &ff::Track| a.label.speaks(l);
        if self.audios.get(self.audio).is_some_and(fits) { Some(self.audio) } else { self.audios.iter().position(fits) }
    }

    /// Какие субтитры включить самим.
    fn auto_sub(&self) -> Option<usize> {
        // Из подходящих берём лучшие, из одинаковых первые.
        let best = |fits: &dyn Fn(&Label) -> bool| {
            let all = self.subs.iter().enumerate().filter(|(_, s)| fits(&s.0));
            all.min_by_key(|(_, s)| s.0.rank()).map(|(i, _)| i)
        };
        let l = match self.opts[set::SUBS] {
            // Если рядом ничего нет, то файл, который сами бросили на окно.
            0 => return best(&|s| s.near).or_else(|| self.subs.iter().position(|s| matches!(s.1, SubSrc::File(_)))),
            set::NO_SUBS => return None,
            n => set::OPTS[set::SUBS].vals[n as usize],
        };
        let l = l.strip_prefix('@').and_then(lang::track_no)?;
        // Язык в файле бывает указан неверно, тогда выручает название дорожки.
        let find = |forced: bool| {
            let ok = |s: &Label| (s.rank() == lang::FORCED) == forced;
            best(&|s| ok(s) && s.speaks(l)).or_else(|| best(&|s| ok(s) && s.mentions(l)))
        };
        // Файл, в имени которого язык не указан.
        let plain = || best(&|s| s.near && s.lang.is_none() && matches!(&*s.text, "" | "full" | "default" | "sdh" | "cc"));
        find(false).or_else(plain).or_else(|| find(true))
    }

    pub fn recycled(&mut self, p: &Path, next: Option<PathBuf>, ok: bool) {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !ok {
            self.open(p);
            return self.say(tr("e_delete"));
        }
        files::set_resume(p, None);
        self.list.retain(|x| x != p);
        self.cache.retain(|c| c.0 != p);
        match next {
            Some(n) => self.open(&n),
            None => self.acts.push(Act::Title("Blik".into())),
        }
        self.say(&trf("binned", &[&name]));
    }

    fn fps(&self) -> f64 {
        let i = match &self.engine {
            Engine::Ff(f) => Some(&f.info),
            _ => self.info.as_ref(),
        };
        i.map(|i| i.fps).filter(|f| *f > 1.0).unwrap_or(25.0)
    }

    fn save_shot(&mut self, p: PathBuf) {
        if !self.has_video || self.busy_shot {
            return;
        }
        if !ff::available() {
            return self.say(tr("shot_ff"));
        }
        let (t, fps) = (self.pos().min(self.duration() - 0.5 / self.fps()).max(0.0), self.fps());
        // На экране последний кадр не позже t, а ffmpeg берёт первый не раньше указанного времени.
        let at = if let Engine::Ff(f) = &self.engine { f.frame_at(0.0) } else { (t - 1.0 / fps + 0.001).max(0.0) };
        self.busy_shot = true;
        self.spawn(move || Msg::Shot { ok: files::shot_path(&p, t).is_some_and(|out| ff::save_frame(&p, at, &out)) });
    }

    /// Один кадр вперёд или назад, воспроизведение встаёт на паузу.
    fn step(&mut self, d: f64) {
        if !self.has_video || !self.ready {
            return;
        }
        if self.playing {
            self.toggle();
        }
        if d > 0.0
            && self.seek_to.is_none()
            && let Engine::Mf(m) = &self.engine
            && m.step()
        {
            return;
        }
        let t = if let Engine::Ff(f) = &self.engine { f.frame_at(d) } else { self.pos() + d / self.fps() };
        self.seek(t, false);
    }

    /// Есть из чего выбирать: единственная дорожка в меню не нужна, если она не из файла.
    fn many_sounds(&self) -> bool {
        self.audios.len() > 1 || self.audios.iter().any(|a| a.file.is_some())
    }

    pub fn has_tracks(&self) -> bool {
        self.kind == Kind::Video && self.is_media() && (self.many_sounds() || !self.subs.is_empty())
    }

    pub fn items(&self) -> Vec<Item> {
        let mut v = vec![];
        if self.page == Page::Sound {
            v.push(Item::Head(tr("where_sound")));
            v.extend((0..self.devices.len()).map(Item::Device));
            return v;
        }
        if self.page == Page::List {
            v.push(Item::ListHead);
            v.extend((0..self.list.len()).map(Item::File));
            return v;
        }
        if self.page == Page::Recent {
            let mut n = (0..self.recent.len()).filter(|n| Some(&self.recent[*n].0) != self.path.as_ref()).map(Item::Recent).peekable();
            if n.peek().is_some() {
                v.push(Item::Head(tr("recents")));
                v.extend(n);
            }
            return v;
        }
        if self.page == Page::Quick {
            for k in [set::SPEED, set::SLEEP, set::SOUND_SHIFT, set::SUB_SHIFT, set::SIZE] {
                if self.can_adjust(k) && (k != set::SIZE || self.sub.is_some()) {
                    v.push(Item::Step(k));
                }
            }
            if self.is_media() {
                v.push(Item::Do(Cmd::Loop));
                if self.duration() > 0.0 {
                    v.push(Item::Do(Cmd::Ab));
                    v.push(Item::Do(Cmd::Goto));
                }
                v.push(Item::Do(Cmd::Sound));
            }
            v.push(Item::Do(Cmd::Top));
            if self.has_video {
                v.push(Item::Do(Cmd::Shot));
            }
            if self.path.is_some() {
                v.extend([Cmd::Reveal, Cmd::Delete].map(Item::Do));
            }
            if self.opts[set::RECENT] == 1 {
                v.push(Item::Do(Cmd::Recent));
            }
            v.push(Item::Do(Cmd::Settings));
            return v;
        }
        if self.many_sounds() {
            v.push(Item::Head(tr("dub")));
            v.extend((0..self.audios.len()).map(Item::Audio));
        }
        if !self.subs.is_empty() {
            v.extend([Item::Head(tr("subs")), Item::NoSubs]);
            v.extend((0..self.subs.len()).map(Item::Sub));
        }
        v
    }

    /// Есть ли сейчас субтитры на экране.
    pub fn subs_shown(&self) -> bool {
        !self.sub_text.is_empty() || self.painter.as_ref().is_some_and(|p| !p.is_empty())
    }

    /// Куда рисовать субтитры ASS: размеры кадра и окна в единицах интерфейса.
    fn sub_view(&self) -> Option<SubView> {
        let ((w, h), full) = match &self.engine {
            Engine::Mf(m) if m.size.0 > 0 => ((m.size.0 as f32, m.size.1 as f32), m.size.1 as f32),
            Engine::Ff(f) if f.info.w > 0 => ((f.info.w as f32, f.info.h as f32), f.info.full.1 as f32),
            _ => return None,
        };
        let (x, y, vw, vh) = self.fitted(w, h);
        let (sw, sh) = self.size();
        let px = sw / self.g.w.max(1) as f32;
        let video = R::new(x * px, y * px, vw * px, vh * px);
        let (l, t) = (video.x.max(0.0), video.y.max(0.0));
        Some(SubView {
            area: R::new(l, t, (video.x + video.w).min(sw) - l, (video.y + video.h).min(sh) - t),
            pixel: video.h / full.max(1.0),
            video,
            zoom: set::SUB_SCALE[self.opts[set::SUB_SIZE] as usize],
            back: self.opts[set::SUB_BACK] == 1,
        })
    }

    /// Обновляет субтитры к текущему моменту; true, если картинка изменилась.
    pub fn update_sub_text(&mut self) -> bool {
        let t = self.pos() - self.shift[1];
        let styled = matches!(self.cues, Lines::Ass(_)) && self.opts[set::SUB_LOOK] == 0 && self.has_video;
        let view = if styled { self.sub_view() } else { None };
        let mut moved = false;
        match (&self.cues, view) {
            (Lines::Ass(d), Some(v)) => {
                if self.painter.is_none() {
                    self.painter = self.g.painter().ok();
                    if let Some(p) = self.painter.as_mut().filter(|_| !self.font_files.is_empty()) {
                        p.add_fonts(&self.font_files);
                    }
                }
                if let Some(p) = &mut self.painter {
                    if self.playing && Instant::now() < self.sub_rest {
                        return false;
                    }
                    moved = p.update(d, t, v);
                }
            }
            _ => moved |= self.painter.take().is_some(),
        }
        let s = if self.cues.is_empty() || self.painter.is_some() { String::new() } else { self.cues.at(t) };
        let new = moved || s != self.sub_text;
        self.sub_text = s;
        new
    }

    /// Привязывает кадр Media Foundation к слою окна.
    fn attach(&mut self) {
        if let Engine::Mf(m) = &self.engine
            && self.has_video
            && m.size.0 > 0
        {
            self.layout_video();
            let h = m.swapchain();
            if h.is_some() {
                let _ = self.g.set_video(h);
            }
        }
    }

    pub fn fitted(&self, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let (ww, wh) = (self.g.w as f32, self.g.h as f32);
        let crop = if self.kind == Kind::Video { self.crop } else { 0 };
        let a = if crop > 0 { self.area.unwrap_or(ff::WHOLE) } else { ff::WHOLE };
        // Всё, что не влезло, просто выходит за край окна.
        let (kx, ky) = (ww / (w * a.2), wh / (h * a.3));
        let k = match crop {
            0 => kx.min(ky),
            1 => (kx * ky).sqrt(),
            _ => kx.max(ky),
        };
        let (vw, vh) = ((w * k).round().max(1.0), (h * k).round().max(1.0));
        ((ww / 2.0 - (a.0 + a.2 / 2.0) * vw).floor(), (wh / 2.0 - (a.1 + a.3 / 2.0) * vh).floor(), vw, vh)
    }

    /// Есть ли что обрезать: полосы по краям окна или вшитые в видео.
    fn can_crop(&self) -> bool {
        let (w, h) = match &self.engine {
            Engine::Mf(m) => (m.size.0 as f32, m.size.1 as f32),
            Engine::Ff(f) => (f.info.w as f32, f.info.h as f32),
            Engine::None => return false,
        };
        let a = self.area.unwrap_or(ff::WHOLE);
        let (ww, wh) = (self.g.w as f32, self.g.h as f32);
        let whole = (ww / w).min(wh / h);
        let fill = (ww / (w * a.2)).max(wh / (h * a.3));
        w > 0.0 && h > 0.0 && fill / whole > 1.005
    }

    fn set_crop(&mut self, m: u8) {
        self.crop = m;
        self.look_for_bars();
        self.layout_video();
        self.say(match m {
            0 => tr("whole"),
            _ if self.area.is_some() && !self.can_crop() => tr("no_bars"),
            1 => tr("crop_1"),
            _ => tr("crop_2"),
        });
    }

    /// Полосы ищем один раз на файл и только если обрезка включена.
    fn look_for_bars(&mut self) {
        if self.crop == 0 || self.area.is_some() || self.looking || self.kind != Kind::Video || !self.has_video {
            return;
        }
        let Some(p) = self.path.clone() else { return };
        self.looking = true;
        let (id, d) = (self.id, self.duration());
        self.spawn(move || Msg::Bars { id, area: ff::bars(&p, d) });
    }

    fn layout_video(&self) {
        if let Engine::Mf(m) = &self.engine
            && m.size.0 > 0
            && m.size.1 > 0
        {
            let (x, y, w, h) = self.fitted(m.size.0 as f32, m.size.1 as f32);
            m.set_size(w as i32, h as i32);
            self.g.place_video(x, y);
        }
    }

    // ---------- управление ----------

    fn gain(&self) -> f32 {
        // Квадрат ближе к восприятию громкости, чем линейная шкала.
        if self.muted { 0.0 } else { self.volume * self.volume * self.fade }
    }

    fn play(&mut self) {
        if self.ended {
            // Начнётся сначала, а это всегда раньше конца фрагмента.
            self.ab_in = matches!(self.ab, Some((_, Some(_))));
        }
        match &mut self.engine {
            Engine::Mf(m) => {
                if self.ended {
                    m.seek(0.0, false);
                }
                m.play();
            }
            Engine::Ff(f) => f.play(),
            Engine::None => return,
        }
        self.ended = false;
        self.playing = true;
        if self.sleep_at.is_none() {
            self.fade_to(1.0);
        }
        self.arm_ab();
        self.keep_awake();
    }

    fn toggle(&mut self) {
        if self.playing {
            match &mut self.engine {
                Engine::Mf(m) => m.pause(),
                Engine::Ff(f) => f.pause(),
                Engine::None => return,
            }
            self.playing = false;
            self.keep_awake();
        } else {
            self.play();
        }
        self.poke();
    }

    pub fn duration(&self) -> f64 {
        match &self.engine {
            Engine::Mf(m) if self.ready => m.duration(),
            Engine::Ff(f) => f.info.duration,
            _ => 0.0,
        }
    }

    pub fn pos(&self) -> f64 {
        if let Some(t) = self.seek_to {
            return t;
        }
        match &self.engine {
            Engine::Mf(m) => m.pos(),
            Engine::Ff(f) => f.pos(),
            _ => 0.0,
        }
    }

    fn seek(&mut self, t: f64, fast: bool) {
        let d = self.duration();
        if !self.ready || d <= 0.0 {
            return;
        }
        let t = t.clamp(0.0, (d - 0.05).max(0.0));
        self.ended = false;
        self.seek_to = Some(t);
        // Перемотали за конец фрагмента: значит, хотят смотреть дальше.
        self.ab_in = self.ab.and_then(|x| x.1).is_some_and(|b| t < b);
        self.sync_sound();
        match &mut self.engine {
            Engine::Mf(m) => {
                // Не копим очередь: пока идёт перемотка, помним только последнюю цель.
                if m.seeking() {
                    self.seek_wait = Some((t, fast));
                } else {
                    m.seek(t, fast);
                }
            }
            Engine::Ff(f) => {
                if !fast {
                    f.seek(t);
                    self.seek_to = None;
                }
            }
            _ => {}
        }
        self.arm_ab();
        self.poke();
    }

    fn skip(&mut self, d: f64) {
        self.seek(self.pos() + d, false);
    }

    fn set_volume(&mut self, v: f32) {
        self.volume = v.clamp(0.0, if self.opts[set::BOOST] == 1 { 2.0 } else { 1.0 });
        self.muted = false;
        self.apply_volume();
    }

    fn push_volume(&mut self) {
        let g = self.gain();
        match &mut self.engine {
            // Свой звук видео молчит, пока играет внешняя дорожка.
            Engine::Mf(m) => m.set_volume(if self.ext.is_some() { 0.0 } else { g }),
            Engine::Ff(f) => f.set_volume(g),
            _ => {}
        }
        if let Some(e) = &mut self.ext {
            e.set_volume(g);
        }
    }

    fn apply_volume(&mut self) {
        self.push_volume();
        if self.drag != Some(Drag::Volume) {
            let s = if self.muted { tr("muted").into() } else { trf("volume", &[&(self.volume * 100.0).round()]) };
            self.say(&s);
        }
        self.dirty = true;
    }

    fn set_rate(&mut self, i: usize) {
        self.rate = i.min(SPEEDS.len() - 1);
        let r = SPEEDS[self.rate];
        match &mut self.engine {
            Engine::Mf(m) => m.set_rate(r),
            Engine::Ff(f) => f.set_rate(r),
            _ => {}
        }
        if self.ext.is_some() {
            self.cue_sound();
        }
        self.arm_ab();
        self.say(&trf("speed_is", &[&self.adjust_text(set::SPEED)]));
    }

    fn set_full(&mut self, on: bool) {
        if on != self.full {
            self.full = on;
            self.acts.push(Act::Fullscreen(on));
            self.poke();
        }
    }

    fn say(&mut self, s: &str) {
        // В окне настроек результат и так виден.
        if self.settings.is_some() {
            self.dirty = true;
            return;
        }
        self.toast = Some((s.into(), Instant::now()));
        self.dirty = true;
        self.tick();
    }

    pub fn is_media(&self) -> bool {
        self.path.is_some() && self.kind != Kind::Image && self.error.is_none()
    }

    /// Не даём экрану гаснуть только во время видео.
    fn keep_awake(&mut self) {
        let on = self.playing && self.kind == Kind::Video;
        if on != self.awake {
            self.awake = on;
            unsafe { SetThreadExecutionState(if on { ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }) };
        }
    }

    pub fn save_config(&mut self) {
        if self.picking.is_some() {
            // Язык не выбран: в следующий раз спросим снова.
            return;
        }
        let mut c = Config::load();
        // Усиление не запоминаем: следующий файл не должен оглушить.
        c.volume = self.volume.min(1.0);
        // Другое окно могло записать своё: прибавляем к тому, что в файле.
        let n = std::mem::take(&mut self.opened[1]);
        c.opened = (c.opened.0 + n.0, c.opened.1 + n.1);
        self.opened[0] = c.opened;
        // Во весь экран размер окна не настоящий: оставляем сохранённый.
        if !self.full {
            let mut wp = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            unsafe {
                let _ = GetWindowPlacement(self.hwnd, &mut wp);
            }
            let (r, k) = (wp.rcNormalPosition, 96.0 / self.g.dpi);
            c.w = ((r.right - r.left) as f32 * k).round() as i32;
            c.h = ((r.bottom - r.top) as f32 * k).round() as i32;
            c.max = self.maximized;
        }
        c.save();
        self.note_visited();
        self.stop();
    }

    // ---------- просмотр фото ----------

    pub fn shown_size(&self) -> (f32, f32) {
        let Some(p) = &self.photo else { return (1.0, 1.0) };
        let swap = (p.orient >= 5) != (self.turns % 2 == 1);
        if swap { (p.size.1, p.size.0) } else { p.size }
    }

    fn fit_view(&self) -> View {
        let (w, h) = self.shown_size();
        let k = (self.g.w as f32 / w).min(self.g.h as f32 / h).min(1.0);
        View { k, x: 0.0, y: 0.0 }
    }

    fn clamp_view(&self, mut v: View) -> View {
        let (w, h) = self.shown_size();
        let mx = ((w * v.k - self.g.w as f32) / 2.0).max(0.0);
        let my = ((h * v.k - self.g.h as f32) / 2.0).max(0.0);
        v.x = v.x.clamp(-mx, mx);
        v.y = v.y.clamp(-my, my);
        v
    }

    fn zoom(&mut self, factor: f32, at: Option<(f32, f32)>) {
        if self.photo.is_some() {
            let k = (self.target.k * factor).clamp(self.fit_view().k, 40.0);
            self.zoom_to(k, at);
        }
    }

    fn zoom_to(&mut self, k: f32, at: Option<(f32, f32)>) {
        let t = self.target;
        let (cx, cy) = at.map_or((0.0, 0.0), |(x, y)| (x - self.g.w as f32 / 2.0, y - self.g.h as f32 / 2.0));
        let r = k / t.k;
        self.target = self.clamp_view(View { k, x: cx - (cx - t.x) * r, y: cy - (cy - t.y) * r });
        self.fit = k <= self.fit_view().k * 1.001;
        self.need_full();
        self.poke();
    }

    /// Фото хранится в размере окна; крупнее читаем, только когда этого уже не хватает.
    fn need_full(&mut self) {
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
    fn photo_box(&self) -> (u32, u32) {
        let (w, h) = (self.g.w, self.g.h);
        if self.turns % 2 == 0 { (w, h) } else { (h, w) }
    }

    /// В памяти оригинал больше 32 МБ, а показан он целиком в окне.
    fn oversized(&self) -> bool {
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

    fn rotate(&mut self) {
        if self.photo.is_some() {
            self.turns = (self.turns + 1) % 4;
            self.fit = true;
            self.view = self.fit_view();
            self.target = self.view;
            self.need_full();
            self.poke();
        }
    }

    fn toggle_fit(&mut self, at: Option<(f32, f32)>) {
        if self.fit {
            self.zoom_to(if self.target.k < 1.0 { 1.0 } else { 2.0 }, at)
        } else {
            self.zoom_to(self.fit_view().k, None)
        }
    }

    // ---------- ввод ----------

    fn dip(&self, x: i32, y: i32) -> (f32, f32) {
        let k = 96.0 / self.g.dpi;
        (x as f32 * k, y as f32 * k)
    }
    pub fn size(&self) -> (f32, f32) {
        self.dip(self.g.w as i32, self.g.h as i32)
    }

    /// Пользователь что-то сделал: показать панель.
    fn poke(&mut self) {
        self.moved = Instant::now();
        self.dirty = true;
        self.tick();
    }

    fn hit(&self, x: f32, y: f32) -> Option<Id> {
        self.layout().into_iter().find(|b| b.1.has(x, y)).map(|b| b.0)
    }

    pub fn nc_hit(&mut self, x: i32, y: i32) -> u32 {
        if self.full {
            return HTCLIENT;
        }
        let (dx, dy) = self.dip(x, y);
        match self.hit(dx, dy) {
            Some(Id::Min) => return HTMINBUTTON,
            Some(Id::Max) => return HTMAXBUTTON,
            Some(Id::Close) => return HTCLOSE,
            Some(_) => return HTCLIENT,
            None => {}
        }
        if dy < 5.0 && !self.maximized {
            HTTOP
        } else if dy < TITLE_H {
            HTCAPTION
        } else {
            HTCLIENT
        }
    }

    pub fn mouse_move(&mut self, x: i32, y: i32) {
        if (x, y) == self.raw && self.inside {
            return; // Windows шлёт ложные движения при смене слоёв
        }
        self.raw = (x, y);
        self.inside = true;
        let (dx, dy) = self.dip(x, y);
        self.mouse = (dx, dy);
        match self.drag {
            Some(Drag::Seek) => {
                let t = self.seek_at(dx);
                self.seek(t, true);
            }
            Some(Drag::Volume) => {
                let v = self.volume_at(dx);
                self.set_volume(v);
            }
            Some(Drag::Pan(px, py)) => {
                let (fx, fy) = (x as f32, y as f32);
                let t = View { x: self.target.x + fx - px, y: self.target.y + fy - py, ..self.target };
                self.target = self.clamp_view(t);
                self.view = self.target;
                self.drag = Some(Drag::Pan(fx, fy));
            }
            Some(Drag::Row(_)) => {}
            None => {
                if let Some(Id::Row(n)) = self.press
                    && (dy - self.press_at.1).abs() > 6.0
                    && let Some(Item::File(k)) = self.items().get(n as usize)
                {
                    self.drag = Some(Drag::Row(*k));
                }
            }
        }
        let was = self.hover;
        self.hover = self.hit(dx, dy);
        if was == Some(Id::Seek) && self.hover != was {
            self.drop_look_later();
        }
        self.update_look();
        self.poke();
    }

    pub fn mouse_leave(&mut self) {
        self.inside = false;
        if self.hover.take() == Some(Id::Seek) {
            self.drop_look_later();
        }
        self.look.shown = None;
        self.mouse = (-1.0, -1.0);
        self.dirty = true;
    }

    fn rect_of(&self, id: Id) -> R {
        self.layout().into_iter().find(|b| b.0 == id).map_or(R::default(), |b| b.1)
    }
    pub fn seek_at(&self, x: f32) -> f64 {
        let r = self.rect_of(Id::Seek);
        ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0) as f64 * self.duration()
    }
    fn volume_at(&self, x: f32) -> f32 {
        let r = self.rect_of(Id::Volume);
        ((x - r.x - 6.0) / (r.w - 12.0).max(1.0)).clamp(0.0, 1.0)
    }

    pub fn mouse_down(&mut self, x: i32, y: i32, dbl: bool) {
        let (dx, dy) = self.dip(x, y);
        self.mouse = (dx, dy);
        self.grab = None;
        self.poke();
        if self.ask.take().is_some() {
            // Щелчок только закрывает окошко.
            (self.press, self.body) = (None, false);
            return;
        }
        (self.press, self.press_at) = (self.hit(dx, dy), (dx, dy));
        if self.settings.is_some() && self.press.is_none() {
            // Щелчок мимо окна настроек закрывает его.
            self.settings = None;
            return;
        }
        if self.menu && !matches!(self.press, Some(Id::Row(_) | Id::Adj(..) | Id::Blank | Id::Tracks | Id::List | Id::Drop(_) | Id::ListAdd | Id::ListSave)) {
            // Щелчок мимо меню только закрывает его.
            self.menu = false;
            self.press = None;
            return;
        }
        // Отклик виден сразу, даже при очень коротком щелчке.
        if let Some(id) = self.press {
            self.fx.retain(|f| f.0 != id);
            self.fx.push((id, 1.0, 1.0));
        }
        match self.press {
            Some(Id::Seek) => {
                self.drag = Some(Drag::Seek);
                let t = self.seek_at(dx);
                self.seek(t, true);
            }
            Some(Id::Volume) => {
                self.drag = Some(Drag::Volume);
                let v = self.volume_at(dx);
                self.set_volume(v);
            }
            Some(_) => {}
            None if self.panel().is_some_and(|p| p.has(dx, dy)) => {}
            None if dbl => {
                if self.photo.is_some() {
                    self.toggle_fit(Some((x as f32, y as f32)));
                } else if self.is_media() {
                    // Первый щелчок уже переключил паузу: возвращаем.
                    self.toggle();
                    self.set_full(!self.full);
                }
            }
            None if self.photo.is_some() => self.drag = Some(Drag::Pan(x as f32, y as f32)),
            None => self.body = true,
        }
    }

    pub fn mouse_up(&mut self, x: i32, y: i32) {
        let (dx, dy) = self.dip(x, y);
        let body = std::mem::take(&mut self.body);
        let press = self.press.take();
        match self.drag.take() {
            Some(Drag::Seek) => {
                let t = self.seek_at(dx);
                self.seek(t, false);
            }
            Some(Drag::Row(n)) => self.move_row(n),
            Some(_) => {}
            None => {
                let hit = self.hit(dx, dy);
                if let Some(id) = press.filter(|p| Some(*p) == hit) {
                    self.click(id);
                } else if body && self.is_media() {
                    self.toggle();
                }
            }
        }
        self.dirty = true;
    }

    pub fn capture_lost(&mut self) {
        self.drag = None;
        self.press = None;
        self.body = false;
        self.dirty = true;
    }

    fn click(&mut self, id: Id) {
        match id {
            Id::Mute => {
                self.muted = !self.muted;
                self.apply_volume();
            }
            Id::Prev => self.go(-1),
            Id::Next => self.go(1),
            Id::Play => self.toggle(),
            Id::Speed => self.set_rate((self.rate + 1) % SPEEDS.len()),
            Id::Loop => self.run(Cmd::Loop),
            Id::Ab => self.mark_ab(),
            Id::Sleep => self.set_sleep((self.sleep + 1) % (set::SLEEP_END + 1)),
            Id::Clock => self.set_opt(set::LEFT, 1 - self.opts[set::LEFT]),
            Id::Full => self.set_full(!self.full),
            Id::Crop => self.set_crop((self.crop + 1) % 3),
            Id::Chapter => self.go_chapter(1),
            Id::Pick(n) => self.pick_lang(n as usize),
            Id::More => self.open_settings(0),
            Id::Tab(n) => self.open_settings(n),
            Id::Shut => self.settings = None,
            Id::Set(n) => self.set_line(n, 0),
            Id::SetBy(n, d) => self.set_line(n, d as i32),
            Id::Tracks => {
                self.menu &= self.menu_at.is_none();
                self.show_page(Page::Tracks);
            }
            Id::Recent(n) => self.open_recent(n as usize),
            Id::List => {
                self.menu &= self.menu_at.is_none();
                self.show_page(Page::List);
            }
            Id::ListAdd => self.acts.push(Act::OpenDialog { add: true }),
            Id::ListSave => self.acts.push(Act::SaveList),
            Id::Drop(n) => {
                if let Some(Item::File(k)) = self.items().get(n as usize) {
                    self.drop_row(*k);
                }
            }
            Id::Adj(k, d) => self.adjust(k, d as i32),
            Id::Row(n) => {
                // Список зависит от того, какое меню открыто: берём пункт до закрытия.
                match self.items().get(n as usize).copied() {
                    // Быстрые настройки меню не закрывают; щелчок по строке с «−» и «+» возвращает как было.
                    Some(Item::Step(k)) => self.adjust(k, 0),
                    Some(Item::Do(c @ (Cmd::Loop | Cmd::Top | Cmd::Recent | Cmd::Sound))) => self.run(c),
                    // Заголовок списка.
                    Some(Item::Head(_) | Item::ListHead) => {}
                    it => {
                        self.menu = false;
                        if let Some(it) = it {
                            self.pick(it);
                        }
                    }
                }
            }
            Id::Blank => {}
            Id::Back => self.skip(-set::SKIP_S[self.opts[set::SKIP] as usize]),
            Id::Forward => self.skip(set::SKIP_S[self.opts[set::SKIP] as usize]),
            Id::ZoomLabel => self.toggle_fit(None),
            Id::Rotate => self.rotate(),
            Id::Open => self.acts.push(Act::OpenDialog { add: false }),
            // Кнопки окна обрабатывает WM_NCLBUTTONUP, ползунки — перетаскивание.
            Id::Min | Id::Max | Id::Close | Id::Seek | Id::Volume => {}
        }
        self.dirty = true;
    }

    pub fn wheel(&mut self, x: i32, y: i32, d: f32) {
        if self.menu || self.settings.is_some() {
            let max = match self.settings {
                Some(t) => TABS[t as usize].lines.len().saturating_sub(self.lines_fit()),
                None => self.items().len().saturating_sub(self.rows_fit()),
            };
            // Клавиш много, а строки там низкие.
            let step = if matches!(self.settings, Some(set::KEYS | set::LANGUAGE)) { 3 } else { 1 };
            self.scroll = (self.scroll as i32 - d.signum() as i32 * step).clamp(0, max as i32) as usize;
            self.dirty = true;
        } else if self.is_media() {
            let v = self.volume + d * 0.05;
            self.set_volume(v);
        } else if self.opts[set::WHEEL] == 1 && unsafe { GetKeyState(VK_CONTROL.0 as i32) } >= 0 {
            // Тачпад крутит по чуть-чуть: листаем, когда набралось целое деление.
            self.flip += d;
            if self.flip.abs() >= 1.0 {
                self.go(-self.flip.signum() as i32);
                self.flip = 0.0;
            }
        } else {
            self.zoom(1.2f32.powf(d), Some((x as f32, y as f32)));
        }
    }

    pub fn key(&mut self, k: VIRTUAL_KEY, ctrl: bool, shift: bool, repeat: bool) {
        if let Some(n) = self.picking {
            return self.pick_key(n, k, repeat);
        }
        if self.ask.is_some() {
            return self.ask_key(k, repeat);
        }
        let code = k.0 | if ctrl { keys::CTRL } else { 0 } | if shift { keys::SHIFT } else { 0 };
        if let Some(i) = self.grab {
            return if repeat { () } else { self.rebind(i, code) };
        }
        let what = keys::find(&self.keys, code);
        if self.settings.is_some() {
            if !repeat && (k == VK_ESCAPE || what == Some(Do::Settings)) {
                self.settings = None;
                self.dirty = true;
                return;
            }
            // Случайная клавиша не должна удалить или переключить файл под окном настроек.
            if !matches!(what, Some(Do::Pause | Do::Louder | Do::Quieter | Do::Mute | Do::Full | Do::Stats)) {
                return;
            }
            self.dirty = true;
        }
        if let Some(d) = what {
            return self.hotkey(d, repeat);
        }
        // Постоянные клавиши.
        match k {
            VK_ESCAPE if self.menu => {
                self.menu = false;
                self.dirty = true;
            }
            VK_ESCAPE => self.set_full(false),
            VK_F11 | VK_RETURN if !repeat => self.set_full(!self.full),
            VK_O if ctrl && !repeat => self.hotkey(Do::Open, repeat),
            VK_LEFT if ctrl => self.go(-1),
            VK_RIGHT if ctrl => self.go(1),
            VK_OEM_PLUS | VK_ADD => self.zoom(1.25, None),
            VK_OEM_MINUS | VK_SUBTRACT => self.zoom(0.8, None),
            VK_NUMPAD0 => self.hotkey(Do::Fit, repeat),
            VK_NUMPAD1 => self.hotkey(Do::Real, repeat),
            _ => {}
        }
    }

    fn hotkey(&mut self, what: Do, repeat: bool) {
        let media = self.is_media();
        let photo = self.photo.is_some();
        match what {
            // Эти можно держать нажатыми.
            Do::Prev => self.go(-1),
            Do::Next => self.go(1),
            Do::Back | Do::Fwd => {
                let d = if what == Do::Fwd { 1 } else { -1 };
                if media {
                    self.skip(set::ARROW_S[self.opts[set::ARROWS] as usize] * d as f64);
                } else {
                    self.go(d);
                }
            }
            Do::Louder | Do::Quieter => {
                let d = if what == Do::Louder { 1.0 } else { -1.0 };
                if media {
                    let v = self.volume + 0.05 * d;
                    self.set_volume(v);
                } else {
                    self.zoom(1.2f32.powf(d), None);
                }
            }
            Do::Fit if photo => self.zoom_to(self.fit_view().k, None),
            Do::Real if photo => self.zoom_to(1.0, None),
            Do::Rotate => self.rotate(),
            Do::SubMinus => self.set_shift(1, -1.0),
            Do::SubPlus => self.set_shift(1, 1.0),
            Do::SoundMinus => self.set_shift(0, -1.0),
            Do::SoundPlus => self.set_shift(0, 1.0),
            Do::FrameBack if media => self.step(-1.0),
            Do::FrameFwd if media => self.step(1.0),
            Do::Slower if media => self.set_rate(self.rate.saturating_sub(1)),
            Do::Faster if media => self.set_rate(self.rate + 1),
            Do::Home if media => self.seek(0.0, false),
            Do::Pause if !media => self.go(1),
            // В открытой очереди Delete убирает строку, а не файл с диска.
            Do::Delete if self.menu && self.page == Page::List => {
                if let Some(Id::Row(n) | Id::Drop(n)) = self.hover
                    && let Some(Item::File(k)) = self.items().get(n as usize)
                {
                    self.drop_row(*k);
                }
            }
            _ if repeat => {}
            Do::Pause => self.toggle(),
            Do::Settings => self.open_settings(0),
            Do::Stats => self.toggle_stats(),
            Do::ChapNext => self.go_chapter(1),
            Do::ChapPrev => self.go_chapter(-1),
            Do::Open => self.acts.push(Act::OpenDialog { add: false }),
            Do::List if self.path.is_some() && self.error.is_none() => self.show_page(Page::List),
            Do::Close => self.acts.push(Act::Close),
            Do::Full => self.set_full(!self.full),
            Do::Device => self.show_page(Page::Sound),
            Do::Goto => self.open_ask(),
            Do::Recent => self.show_page(Page::Recent),
            Do::Last => self.open_last(),
            Do::Mute if media => self.click(Id::Mute),
            Do::Loop if media => self.click(Id::Loop),
            Do::Ab if media => self.mark_ab(),
            Do::Sleep if self.can_adjust(set::SLEEP) => self.set_sleep((self.sleep + 1) % (set::SLEEP_END + 1)),
            Do::Crop if self.kind == Kind::Video && self.has_video => self.click(Id::Crop),
            Do::Subs if !self.subs.is_empty() => {
                let n = self.sub.map_or(0, |n| n + 1);
                self.pick(if n < self.subs.len() { Item::Sub(n) } else { Item::NoSubs });
            }
            Do::Audio if self.audios.len() > 1 => self.pick(Item::Audio((self.audio + 1) % self.audios.len())),
            Do::Shot if self.has_video => self.pick(Item::Do(Cmd::Shot)),
            Do::Top => self.pick(Item::Do(Cmd::Top)),
            Do::Delete if self.drag.is_none() => self.pick(Item::Do(Cmd::Delete)),
            _ => {}
        }
    }

    /// Нажали клавишу, пока строка в настройках её ждёт.
    fn rebind(&mut self, i: usize, code: u16) {
        self.dirty = true;
        self.note.clear();
        let new = match VIRTUAL_KEY(code & 0xFF) {
            VK_ESCAPE => return self.grab = None,
            VK_BACK => 0,
            // Ctrl и Shift сами по себе: ждём саму клавишу.
            _ if !keys::allowed(code) => return,
            _ => code,
        };
        self.grab = None;
        if let Some(n) = keys::assign(&mut self.keys, i, new) {
            self.note = trf("unbound", &[&keys::name(new), &tr(keys::BINDS[n].name)]);
        }
        self.save_keys();
    }

    fn save_keys(&self) {
        let mut c = Config::load();
        c.keys = self.keys;
        c.save();
    }

    /// Подсказка с нынешними клавишами вместо {имён}.
    pub fn with_keys(&self, s: &str) -> String {
        keys::fill(&self.keys, s)
    }

    pub fn media_key(&mut self, code: u32) -> bool {
        // Коды APPCOMMAND_MEDIA_* из winuser.h.
        match code {
            14 => self.toggle(),
            46 if !self.playing => self.toggle(),
            47 | 13 if self.playing => self.toggle(),
            11 => self.go(1),
            12 => self.go(-1),
            _ => return false,
        }
        true
    }

    // ---------- окно и таймеры ----------

    pub fn resized(&mut self, w: u32, h: u32, max: bool) {
        self.maximized = max;
        let dpi = self.g.dpi;
        let _ = self.g.resize(w, h, dpi);
        self.layout_video();
        self.target = if self.fit { self.fit_view() } else { self.clamp_view(self.target) };
        self.view = self.target;
        self.need_full();
        self.render();
    }

    pub fn dpi(&mut self, dpi: f32) {
        let (w, h) = (self.g.w, self.g.h);
        let _ = self.g.resize(w, h, dpi);
        // Кадры готовились под прежний масштаб экрана.
        self.drop_look();
        self.dirty = true;
    }

    /// Какой курсор показывать над содержимым окна.
    pub fn cursor(&self) -> Cursor {
        if self.cursor_hidden() {
            Cursor::Hidden
        } else if self.settings.is_some() {
            Cursor::Arrow
        } else if self.can_pan() && matches!(self.drag, Some(Drag::Pan(..))) {
            Cursor::Grabbing
        } else if self.can_pan() && self.drag.is_none() && self.hover.is_none() {
            Cursor::Grab
        } else {
            Cursor::Arrow
        }
    }

    /// Фото больше окна, есть что двигать.
    fn can_pan(&self) -> bool {
        let (w, h) = self.shown_size();
        let k = self.target.k;
        self.photo.is_some() && (w * k > self.g.w as f32 + 0.5 || h * k > self.g.h as f32 + 0.5)
    }

    pub fn cursor_hidden(&self) -> bool {
        self.full && !self.ui_wanted() && self.inside
    }

    /// Кнопки не прячем: стартовый экран, ошибка, музыка. На паузе прячем,
    /// чтобы кадр можно было рассмотреть.
    fn ui_pinned(&self) -> bool {
        self.path.is_none() || self.error.is_some() || self.kind == Kind::Audio || self.drag.is_some() || self.menu || self.ask.is_some() || self.settings.is_some()
    }

    pub fn ui_wanted(&self) -> bool {
        let (x, y) = self.mouse;
        self.ui_pinned()
            || self.moved.elapsed() < Duration::from_millis(set::HIDE_MS[self.opts[set::HIDE] as usize])
            || (self.inside && (self.hover.is_some() || self.panel().is_some_and(|p| p.has(x, y))))
    }

    pub fn toast_alpha(&self) -> f32 {
        self.toast.as_ref().map_or(0.0, |t| ((1.3 - t.1.elapsed().as_secs_f32()) / 0.2).clamp(0.0, 1.0))
    }

    /// Таймер живёт, только пока на экране есть что обновлять.
    pub fn tick(&mut self) {
        // Надписи в ASS бывают привязаны к отдельным кадрам.
        let subs = if self.cues.is_empty() || !self.playing { 0 } else if self.painter.is_some() { 30 } else { 80 };
        if subs != self.sub_timer {
            self.sub_timer = subs;
            unsafe {
                if subs > 0 {
                    SetTimer(Some(self.hwnd), T_SUB, subs, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_SUB);
                }
            }
        }
        let shown = self.alpha > 0.0 || self.ui_wanted();
        let hiding = shown && !self.ui_pinned();
        let clock = shown && self.playing && self.is_media();
        let want = hiding || clock || self.toast.is_some() || self.stats.is_some();
        if want != self.ticking {
            self.ticking = want;
            unsafe {
                if want {
                    SetTimer(Some(self.hwnd), T_UI, 200, None);
                } else {
                    let _ = KillTimer(Some(self.hwnd), T_UI);
                }
            }
        }
    }

    pub fn timer(&mut self, id: usize) {
        match id {
            T_UI => {
                let want = self.ui_wanted();
                if (want && self.playing && self.is_media()) || (!want && self.alpha > 0.0) || (self.toast.is_some() && self.toast_alpha() < 1.0) {
                    self.dirty = true;
                }
                if self.stats.is_some() && self.stats_at.elapsed() >= Duration::from_millis(900) {
                    self.update_stats();
                }
                // Файл без оглавления или медленный диск: не мучаем его.
                if let Some((t, job)) = &self.look.busy
                    && t.elapsed().as_secs() >= 4
                {
                    job.cancel();
                    self.look.off = true;
                }
                if self.cursor_hidden() {
                    unsafe { SetCursor(None) };
                }
                self.tick();
            }
            T_REST => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_REST);
                }
                self.note_visited();
                if self.oversized() {
                    let (p, fit) = (self.photo.as_ref().unwrap().path.clone(), self.photo_box());
                    self.loading_full = true;
                    self.request(p, fit);
                } else if self.photo.is_some() {
                    self.g.trim();
                }
                crate::gfx::compact();
            }
            T_SOUND => {
                if self.ext.is_none() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), T_SOUND);
                    }
                }
                self.sync_sound();
            }
            T_FREE => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_FREE);
                }
                self.g.free_ui();
            }
            T_LOOK => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_LOOK);
                }
                if self.hover != Some(Id::Seek) {
                    self.look.pics = vec![];
                }
            }
            T_AB => self.check_ab(),
            T_SLEEP => self.check_sleep(),
            T_SHIFT => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), T_SHIFT);
                }
                self.apply_shift();
            }
            T_SUB => self.dirty |= self.update_sub_text(),
            T_GIF => {
                let _ = unsafe { KillTimer(Some(self.hwnd), T_GIF) };
                if let Some(p) = &mut self.photo
                    && let Some(g) = &mut p.gif
                    && let Ok(ms) = g.step()
                {
                    unsafe {
                        let _ = p.bmp.CopyFromMemory(None, g.canvas.as_ptr() as _, g.w * 4);
                        SetTimer(Some(self.hwnd), T_GIF, ms, None);
                    }
                    self.dirty = true;
                }
            }
            T_RECOVER => {
                let _ = unsafe { KillTimer(Some(self.hwnd), T_RECOVER) };
                self.recover();
            }
            _ => {}
        }
    }

    /// Драйвер перезапустился или видеокарта сменилась: пересоздаём устройство.
    pub fn recover(&mut self) {
        let (w, h, dpi) = (self.g.w, self.g.h, self.g.dpi);
        self.keep_place();
        self.stop();
        self.photo = None;
        self.art = None;
        self.ctx = None;
        self.g.release_target();
        match Gfx::new(self.hwnd, w, h, dpi) {
            Ok(g) => {
                self.g = g;
                if let Some(p) = self.path.clone() {
                    self.visit(&p, false);
                }
                self.dirty = true;
            }
            Err(_) => {
                // Устройство ещё не вернулось: повторим через секунду.
                self.dirty = false;
                unsafe { SetTimer(Some(self.hwnd), T_RECOVER, 1000, None) };
            }
        }
    }
}

/// Временная папка для шрифтов из видео; у каждого файла своя.
fn font_dir(id: u32) -> PathBuf {
    std::env::temp_dir().join("blik-fonts").join(format!("{}-{id}", std::process::id()))
}

/// Убирает шрифты, оставшиеся после сбоя: они старше суток.
fn sweep_fonts() {
    for e in std::fs::read_dir(std::env::temp_dir().join("blik-fonts")).into_iter().flatten().flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if old.is_some_and(|a| a.as_secs() > 86400) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}
