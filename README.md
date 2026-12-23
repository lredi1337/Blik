<div align="center">

<img src="docs/images/icon.png" width="96" alt="Blik icon">

# Blik

**Video, music and photos in one small, fast player for Windows.**

One 1.7 MB file. No installer, no ads, no network access. Free and open source.

[![Windows 10/11](https://img.shields.io/badge/Windows-10%20%2F%2011-1f1f23?style=flat-square)](#getting-started)
[![Rust](https://img.shields.io/badge/made_with-Rust-1f1f23?style=flat-square)](#how-it-is-built)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f23?style=flat-square)](LICENSE)
[![Latest version](https://img.shields.io/github/v/release/lredi1337/Blik?style=flat-square&color=ff8a4c&label=version)](https://github.com/lredi1337/Blik/releases/latest)

[![Download blik.exe](https://img.shields.io/badge/Download-blik.exe-ff8a4c?style=for-the-badge)](https://github.com/lredi1337/Blik/releases/latest/download/blik.exe)

English · [Русский](README.ru.md)

<img src="docs/images/video.png" width="800" alt="Blik playing a video with subtitles">

</div>

## Why Blik

- **It is tiny.** The whole player is one 1.7 MB file. Other open source players take 15 to 150 MB to download.
- **It is light.** About 10 MB of memory with nothing open and about 90 MB with a Full HD video. VLC took 247 MB for the same video.
- **It replaces two programs.** Films and music play in the same window where you browse and zoom photos.
- **It stays out of the way.** Controls appear when you move the mouse, then the picture is all you see.
- **It speaks your language.** 20 interface languages, chosen on the first start.
- **It keeps to itself.** Blik never goes online. Settings and history are plain text files next to the program.

You also get styled ASS subtitles, audio from separate files, a queue, A–B repeat, a sleep timer, a frame preview above the timeline, chapters, volume up to 200% and hotkeys you can change.

| Photos | Music |
|---|---|
| <img src="docs/images/photo.png" alt="A photo in Blik"> | <img src="docs/images/music.png" alt="Music with cover art in Blik"> |
| **Settings** | **First start** |
| <img src="docs/images/settings.png" alt="Blik settings"> | <img src="docs/images/language.png" alt="Choosing a language"> |

## Compared with other players

### Memory

The same files played on the same laptop, median of three runs:

| | Blik 0.1.0 | MPC-HC 2.7.3 | VLC 3.0.23 |
|---|--:|--:|--:|
| Full HD video, memory in use | 89 MB | **78 MB** | 247 MB |
| Full HD video, memory reserved | **103 MB** | 206 MB | 295 MB |
| MP3, memory in use | 18 MB | **12 MB** | 19 MB |
| MP3, memory reserved | **23 MB** | 94 MB | 52 MB |

"In use" is the private working set, the number Task Manager shows. "Reserved" is the commit size: what the program has asked Windows to set aside, in memory or in the page file. MPC-HC uses a little less memory at any moment, and Blik reserves the least.

<details>
<summary>How this was measured</summary>

- Laptop: Intel Core i5-8250U, 8 GB of memory, Windows 11 Pro, December 2026.
- Files: H.264 1920×1080, 30 fps, 10 Mbit/s; MP3. Both were silent.
- Each player was started with the file and left alone for 7 seconds, then measured four times, a second apart.
- Blik and VLC were maximised for the video; MPC-HC opened a slightly smaller window. MPC-HC came with K-Lite Codec Pack.
- Seeking and other features add to this. Blik showed 147 MB right after several jumps through a video. The other players were not measured that way.
- Processor load is not in the table: it differed more between runs than between players, and stayed at about 10% of one core or less for all three.
- Players that are not in this table were not measured.

</details>

### Open source players at a glance

| Player | Windows download | Plays with | Photos | Systems |
|---|--:|---|---|---|
| **Blik** | **1.7 MB** | codecs built into Windows, FFmpeg if you add it | browse, zoom, rotate | Windows |
| [MPC-BE](https://github.com/Aleksoid1978/MPC-BE) | 15 MB | its own codecs | – | Windows |
| [MPC-HC](https://github.com/clsid2/mpc-hc) | 23 MB | its own codecs (LAV Filters) | – | Windows |
| [QMPlay2](https://github.com/zaps166/QMPlay2) | 25 MB | its own codecs (FFmpeg) | – | Windows, Linux, macOS |
| [mpv](https://github.com/mpv-player/mpv) | 27 MB | its own codecs (FFmpeg) | – | Windows, Linux, macOS |
| [mpv.net](https://github.com/mpvnet-player/mpv.net) | 36 MB | mpv | – | Windows |
| [VLC](https://github.com/videolan/vlc) | 38 MB | its own codecs | – | almost everything |
| [Screenbox](https://github.com/huynhsontung/Screenbox) | 152 MB* | VLC | – | Windows |
| [ImageGlass](https://github.com/d2phap/ImageGlass) | 36 MB | photos only | 90+ formats | Windows, Linux, macOS |

<sub>Smallest 64-bit Windows package of the latest release, December 2026. "–" means the project does not present itself as a photo viewer; some of these can still show a picture. * One package for all processor types.</sub>

Blik is this small because it uses the codecs Windows already has. That is also its limit: for rare formats you need FFmpeg, which is much bigger than Blik itself.

### When another player suits you better

- **VLC**: discs, network streams, and the same player on every device.
- **mpv**: scripts, shaders and full control from the command line.
- **MPC-HC**: more video settings, HDR renderers, subtitle search and videos from websites.
- **ImageGlass**: a dedicated photo viewer with many more formats.

Blik plays files from your computer. It does not open links, discs or Blu-ray picture subtitles. It is also new, so expect rough edges and [tell me about them](https://github.com/lredi1337/Blik/issues).

## Getting started

[Download `blik.exe`](https://github.com/lredi1337/Blik/releases/latest/download/blik.exe) and put it in a folder of its own: settings are saved next to it.

The file is not signed, so Windows may show "Windows protected your PC" on the first start. Press **More info** → **Run anyway**, or [build it yourself](#building).

Run it, choose your language and drop a file onto the window, or press **Open file**. To open files from Explorer with Blik, go to Settings → About → **Open files with Blik** and pick it in Windows Settings.

FFmpeg is optional. Install it with `winget install Gyan.FFmpeg`, or put `ffmpeg.exe` and `ffprobe.exe` next to `blik.exe` or anywhere in `PATH`. Blik needs them for:

- formats that Windows does not know;
- choosing audio tracks, embedded subtitles and chapters;
- audio from separate files;
- the preview above the timeline;
- saving frames.

Without FFmpeg, everything Windows can play still works. Settings → About shows whether it was found.

A file opened from Explorer goes to the window that is already running. For a second window, run `blik.exe` without a file. To give every file its own window, turn off **Open everything in one window** in Settings.

## Keys

| Key | Video and music | Photos |
|---|---|---|
| Space | pause | next |
| ← → | seek 5 s | browse |
| ↑ ↓, wheel | volume, up to 200% | zoom |
| PageUp / PageDown, Ctrl+← → | previous or next file in the folder or queue | same |
| Q | queue: what plays next | same |
| Ctrl+G | go to time: type digits and press Enter | |
| Ctrl+H | recent files | same |
| Ctrl+Shift+T | open the previous file | same |
| D | audio device | |
| F, F11, Enter, double-click | full screen | full screen (double-click: zoom) |
| [ ] | speed | |
| C | crop black bars: off, a little, fill the screen | |
| S / A | next subtitles / next audio track | |
| N / B | next / previous chapter, if the file has any | |
| M, L, Home | mute, repeat, back to the beginning | |
| X | A–B repeat: start, end, off | |
| Z | sleep timer: 15–120 minutes or the end of the file | |
| , and . | previous / next frame | |
| P | save the frame to Pictures\Blik | |
| J K / G H | audio / subtitles earlier and later | |
| T / Delete | always on top / move to Recycle Bin | same |
| R, 0, 1 | | rotate, fit to window, actual size |
| Tab / F1 | statistics / settings | same |
| O / Esc | open a file / leave full screen | same |
| Ctrl+W | close the player | same |

To change a key, open Settings → Keys, click a row and press the new key, with Ctrl or Shift if you like. Backspace leaves the action without a key. **Reset keys** in Settings → About brings the original ones back.

Right-click for a short menu: speed, delays, repeat and actions with the file. The gear button or F1 opens all settings. Changes apply at once.

## Subtitles

`.srt`, `.vtt` and `.ass` files next to the video turn on by themselves. The language can be part of the name: `film.en.srt`, `film.en.full.srt`, `film.forced.eng.srt`. Of several files in one language, Blik prefers `default`, then ordinary ones, then `sdh`, then `forced`. Pick embedded ones with the CC button. A subtitle file with any name can be dropped onto the window or opened together with the video.

ASS and SSA keep their look: colors, fonts (including those embedded in the video), position, outline, shadow, rotation, drawings, fades and movement. Blur, complex masks, perspective and karaoke syllable highlighting are not supported. You can switch to plain text in Settings.

Picture subtitles from Blu-ray and DVD are not shown.

## Audio from a separate file

Drop an MKA, AAC, AC3, DTS or FLAC file onto a playing video. It replaces the sound and keeps your place. Switch tracks with the CC button or A. A file with the same name as the video is added to the list automatically. MP3 and other music is attached only when the name matches; otherwise it opens as usual. This needs FFmpeg.

## Queue and playlists

Drop several files, or a folder together with files, or select several in the Open window or in Explorer and press Enter. The button at the bottom or Q shows the list. Drag rows to reorder them. The cross or Delete removes a row from the queue; the file itself stays. Files dropped while the list is open go to the end.

The floppy disk button saves the queue as `.m3u8`. Such playlists, and `.m3u`, open like any other file.

## A–B repeat and sleep timer

Press X where the part starts and X where it ends, and it plays in a loop. A third press turns it off. If you seek past the end, playback goes on as usual.

The sleep timer fades the sound out over the last 10 seconds and then pauses. Your place in the video is remembered, and the screen and computer go to sleep according to your Windows settings. Moving to the next file does not reset the timer.

Click the time at the bottom to see how much is left.

## Audio device

Press D, right-click, or open Settings. The choice is remembered. If the device is disconnected, sound goes to the Windows default and returns once it is connected again.

## Timeline preview

Point at the timeline to see the frame from that moment. In long and 4K videos this is the nearest key frame, so it can be a few seconds early. It needs FFmpeg and can be turned off in Settings.

## Languages

English, Russian, German, Spanish, French, Italian, Portuguese (Brazil), Dutch, Polish, Czech, Romanian, Ukrainian, Turkish, Indonesian, Vietnamese, Hindi, Chinese (Simplified and Traditional), Japanese and Korean.

The first time Blik starts, it asks for your language. The question is in English, and your Windows language is already highlighted if it is on the list. You can change the language later in Settings → Language.

If Blik is in a folder where it cannot save its settings, it does not ask and uses your Windows language, or English if yours is not on the list.

Most translations have not been checked by native speakers yet, so corrections are welcome.

To add a language:

1. Copy `lang/en.txt` and name it after the language code.
2. Translate the text to the right of ` = `. Keep inserts such as `{0}` and `{back}`.
3. Add a line to `ALL` in `src/lang.rs` and raise `N` below it by one.
4. Run `cargo test`. It checks that nothing is missing.

Right-to-left languages such as Arabic and Hebrew need a mirrored window, which is not there yet.

## Files Blik keeps

They are stored next to `blik.exe`:

- `blik.ini`: settings;
- `blik-history.txt`: where you stopped in videos longer than 3 minutes, the last 100;
- `blik-recent.txt`: recent files, the last 30.

You can clear the history and recent files in Settings → About.

## Building

You need Rust with the MSVC toolchain.

    cargo build --release

The result is `target/release/blik.exe`.

`blik.exe --register` adds Blik to Default apps in Windows, and `--unregister` removes it.

## How it is built

Comments in the code are in Russian.

| File in `src` | What it does |
|---|---|
| `mf.rs` | main engine: Media Foundation; the graphics card decodes video, which goes straight to the Windows compositor |
| `ff.rs` | fallback engine: external `ffmpeg.exe` and `ffprobe.exe` |
| `sound.rs` | list of audio devices and the chosen one |
| `boost.rs` | volume above 100%, protected from distortion |
| `image.rs` | photos through Windows codecs (WIC), the rest through FFmpeg |
| `subs.rs`, `ass.rs`, `assdraw.rs` | reading and drawing subtitles |
| `files.rs` | file types, playlists, history and saved settings |
| `keys.rs` | hotkeys |
| `lang.rs` and the `lang` folder | interface languages |
| `settings.rs` | list of settings and the tabs of the settings window |
| `gfx.rs`, `ui.rs` | drawing: Direct2D and DirectComposition |
| `gpu.rs` | how busy the video decoder is, for the statistics |
| `register.rs` | adding Blik to Default apps |
| `app.rs`, `main.rs` | player state and controls, the window |

## License

[MIT](LICENSE) © 2026 [lredi1337](https://github.com/lredi1337)

You may use, change and share Blik, also in paid products. One condition: keep the copyright line with the author's name and the license text in every copy and in anything built from this code.

The libraries Blik uses are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
