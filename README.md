<div align="center">

<img src="docs/images/icon.png" width="96" alt="Blik icon">

# Blik

**Video, music and photos in one small, fast player for Windows.**

One 2.6 MB file. No installer, no ads, no network access. Free and open source.

[![Windows 10/11](https://img.shields.io/badge/Windows-10%20%2F%2011-1f1f23?style=flat-square)](#getting-started)
[![Rust](https://img.shields.io/badge/made_with-Rust-1f1f23?style=flat-square)](#how-it-is-built)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f1f23?style=flat-square)](LICENSE)
[![Latest version](https://img.shields.io/github/v/release/lredi1337/Blik?style=flat-square&color=ff8a4c&label=version)](https://github.com/lredi1337/Blik/releases/latest)

[![Download blik.exe](https://img.shields.io/badge/Download-blik.exe-ff8a4c?style=for-the-badge)](https://github.com/lredi1337/Blik/releases/latest/download/blik.exe)

English · [Русский](README.ru.md)

<img src="docs/images/video.png" width="800" alt="Blik playing a video with subtitles">

</div>

## Status

The newest version is **1.0.0 RC1**, a preview that is still being tested: [download it here](https://github.com/lredi1337/Blik/releases/tag/v1.0.0-rc.1). The download button above gives the stable 0.1.0, which is older and does not have everything described below.

New since the first version:

- own H.264 and HEVC decoding on the graphics card, and own reading of MKV and MP4: a Full HD film takes about a third of the memory it used to;
- 4K at 60 frames per second, HDR and 10-bit colours, picture settings;
- music without gaps, a ten-band equaliser, exclusive output;
- ASS subtitles checked against libass, picture subtitles, a second subtitle track;
- zooming into a video, bookmarks, saving a part exactly on the marked frames, a contact sheet;
- a choice of what happens when everything has played, and command line options;
- playback goes on by itself after a drive comes back, and your place survives a crash.

RC1 has passed 1000 seeks, 500 file switches, 500 track changes and a set of damaged files; an earlier build played two videos and music for four hours straight with no memory leak, then survived four hours of the computer sleeping. An unbroken eight-hour run has not been done yet. Not tried yet: AMD graphics, Windows 10, a real HDR screen, several monitors. The full list of changes is in [CHANGELOG.md](CHANGELOG.md).

## Why Blik

- **It is tiny.** The whole player is one 2.6 MB file. Other open source players take 15 to 150 MB to download.
- **It is light.** About 8 MB of memory with nothing open and 30 MB with a Full HD test video, where MPC-HC took 64 MB and VLC 218 MB. In 4K it takes 194 MB, MPC-HC 237 MB.
- **It replaces two programs.** Films and music play in the same window where you browse and zoom photos.
- **It stays out of the way.** Controls appear when you move the mouse, then the picture is all you see.
- **It speaks your language.** 20 interface languages, chosen on the first start.
- **It keeps to itself.** Blik never goes online: even "Check for updates" only opens the download page in your browser. Settings and history are plain text files next to the program.

You also get HDR shown correctly on ordinary screens, styled ASS and Blu-ray subtitles, two subtitle tracks at once, an equaliser and night mode, skipping openings in series, audio from separate files, a queue, A–B repeat, a sleep timer, a frame preview above the timeline, volume up to 200% and hotkeys you can change.

| Photos | Music |
|---|---|
| <img src="docs/images/photo.png" alt="A photo in Blik"> | <img src="docs/images/music.png" alt="Music with cover art in Blik"> |
| **Settings** | **First start** |
| <img src="docs/images/settings.png" alt="Blik settings"> | <img src="docs/images/language.png" alt="Choosing a language"> |

## Compared with other players

### Memory

The same files played on the same laptop:

| Memory in use | Blik 1.0.0 RC1 | MPC-HC 2.7.3 | VLC 3.0.23 |
|---|--:|--:|--:|
| Full HD H.264 | **30 MB** | 64 MB | 218 MB |
| Full HD H.264, reserved | **52 MB** | 98 MB | 262 MB |
| Full HD H.264 with ASS subtitles, 78 Mbit/s | **34 MB** | 185 MB | 248 MB |
| Full HD HEVC, HDR | **81 MB** | 85 MB | 401 MB |
| Full HD AV1 | **122 MB** | 155 MB | 137 MB |
| 4K HEVC 10-bit, 109 Mbit/s | **194 MB** | 237 MB | 1,334 MB |
| the same, video memory | **191 MB** | 562 MB | 1,170 MB |
| MP3 | 14 MB | **10 MB** | 16 MB |
| MP3, reserved | **18 MB** | 91 MB | 50 MB |
| FLAC | 13 MB | **11 MB** | 17 MB |

"In use" is the private working set, the number Task Manager shows. "Reserved" is the commit size: what the program has asked Windows to set aside, in memory or in the page file. An ordinary Full HD film takes about 35 MB in Blik.

Blik was the lightest with every video here. After ten seeks in the 4K file it holds 216 MB and MPC-HC 374 MB. Music is the exception: MPC-HC uses 2–4 MB less there, because Blik draws its window with the graphics card.

In these runs Blik showed every video frame and landed all ten seeks. An earlier AV1 run, while another program was taking up memory, showed only 25% of the frames, so all AV1 runs were repeated: this laptop decodes AV1 on the processor, with little to spare. The first frame appeared 0.3–0.4 s after the start, in VLC after 1–3 s.

<details>
<summary>How this was measured</summary>

- Laptop: Intel Core i5-8250U with Intel UHD 620, 8 GB of memory, Windows 11 Pro, December 2026.
- Files made by `tools/clips.ps1`, 24 fps. Median of three runs; one for FLAC. VLC was measured with a slightly older build of Blik next to it, except for AV1.
- `tools/compare.ps1` does all of it: it starts the players one by one on a hidden desktop in windows of the same size, seeks every player to the same places, and counts memory together with child processes.
- On a hidden desktop MPC-HC decodes but does not draw the picture, so its frames could not be checked and its numbers may be a little low.
- MPC-HC came with K-Lite Codec Pack and kept its usual output and decoder settings.
- Other programs were running, so processor load is not in the table.
- Players that are not in this table, such as mpv and MPC-BE, were not measured.

</details>

### Open source players at a glance

| Player | Windows download | Plays with | Photos | Systems |
|---|--:|---|---|---|
| **Blik** | **2.6 MB** | codecs built into Windows, FFmpeg if you add it | browse, zoom, rotate | Windows |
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

Blik plays files from your computer. It does not open links or discs. It is also new, so expect rough edges and [tell me about them](https://github.com/lredi1337/Blik/issues).

## Getting started

[Download `blik.exe`](https://github.com/lredi1337/Blik/releases/latest/download/blik.exe) and put it in a folder of its own: settings are saved next to it.

The file is not signed, so Windows may show "Windows protected your PC" on the first start. Press **More info** → **Run anyway**, or [build it yourself](#building).

Run it, choose your language and drop a file onto the window, or press **Open file**. To open files from Explorer with Blik, go to Settings → About → **Open files with Blik** and pick it in Windows Settings.

FFmpeg is optional. Install it with `winget install Gyan.FFmpeg`, or put `ffmpeg.exe` and `ffprobe.exe` next to `blik.exe` or anywhere in `PATH`. Blik needs them for:

- formats that Windows does not know;
- choosing audio tracks, embedded and picture subtitles, chapters;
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
| Ctrl+B | bookmark here, with a name if you like | |
| Ctrl+H | recent files | same |
| Ctrl+Shift+T | open the previous file | same |
| D | audio device | |
| F, F11, Enter, double-click | full screen | full screen (double-click: zoom) |
| [ ] / W held | speed / 2× while held; so does the left button held on the video | |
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
| I | skip the opening or credits | |
| Y U / Ctrl+F / Ctrl+C | previous and next line / find a line / copy it | |
| R, V | rotate, mirror | same |
| Ctrl+wheel, Ctrl+plus / minus | zoom the picture; drag it to move | |
| 0, 1 | 0: whole picture again | fit to window, actual size |
| Ctrl+M | move to the next screen | same |
| Tab / F1 | statistics / settings | same |
| O / Esc | open a file / leave full screen | same |
| Ctrl+W | close the player | same |

To change a key, open Settings → Keys, click a row and press the new key, with Ctrl or Shift if you like. Backspace leaves the action without a key. **Reset keys** in Settings → About brings the original ones back.

The middle button, side buttons and wheel can be changed in Settings → Window. Start typing in the settings window to find a setting or a key.

Right-click for a short menu: speed, delays, repeat and actions with the file. The gear button or F1 opens all settings. Changes apply at once.

## Subtitles

`.srt`, `.vtt` and `.ass` files next to the video turn on by themselves. The language can be part of the name: `film.en.srt`, `film.en.full.srt`, `film.forced.eng.srt`. Of several files in one language, Blik prefers `default`, then ordinary ones, then `sdh`, then `forced`. Pick embedded ones with the CC button. A subtitle file with any name can be dropped onto the window or opened together with the video.

ASS and SSA keep their look: colors, fonts (including those embedded in the video), position, outline, shadow, rotation, drawings, fades, movement, blur, masks, perspective and karaoke. You can switch to plain text in Settings.

Picture subtitles from Blu-ray, DVD and TV are shown too, from inside the video or from `.sup` and `.idx` files. This needs FFmpeg.

The menu can turn on a second track. Ctrl+F searches the lines.

If subtitles drift further off as the video goes on, line them up with G and H near the beginning and choose Tools → **Subtitles are on time here: start** in the menu. Do the same near the end. The same menu saves the corrected subtitles as a new file next to the video.

## Audio from a separate file

Drop an MKA, AAC, AC3, DTS or FLAC file onto a playing video. It replaces the sound and keeps your place. Switch tracks with the CC button or A. A file with the same name as the video is added to the list automatically. MP3 and other music is attached only when the name matches; otherwise it opens as usual. This needs FFmpeg.

## Queue and playlists

Drop several files, or a folder together with files, or select several in the Open window or in Explorer and press Enter. The button at the bottom or Q shows the list. Drag rows to reorder them. The cross or Delete removes a row from the queue; the file itself stays. Files dropped while the list is open go to the end.

Buttons above the list search it, sort it by name and shuffle it. After a restart, **Previous queue** on the start screen brings the last one back.

The floppy disk button saves the queue as `.m3u8`. Such playlists, and `.m3u`, open like any other file.

## A–B repeat and sleep timer

Press X where the part starts and X where it ends, and it plays in a loop. A third press turns it off. If you seek past the end, playback goes on as usual.

The sleep timer fades the sound out over the last 10 seconds and then pauses. Your place in the video is remembered, and the screen and computer go to sleep according to your Windows settings. Moving to the next file does not reset the timer.

Click the time at the bottom to see how much is left.

## Bookmarks, saving a part, contact sheet

Ctrl+B puts a bookmark at the current place. Bookmarks show as blue dots on the timeline, and the menu lists them all.

In the menu, **Tools** saves the part marked with X as a separate file. Nothing is re-encoded, so the quality stays the same, but the part starts at the keyframe before your mark, usually a few seconds earlier. Blik tells you by how much. A contact sheet puts 20 frames from the whole video on one picture. Both need FFmpeg.

**Save the A–B part exactly** in the same menu starts and ends on the very frames you marked. For H.264 and HEVC only the edges are re-encoded and the middle is copied as it is. For other formats, and if the pieces do not join cleanly, the whole part is re-encoded, and Blik says so.

## When everything has played

Settings can tell Blik to start over, close, put the computer to sleep or shut it down after the last file or the whole queue. Before sleep and shutdown there are 30 seconds to change your mind: any key or click cancels.

**Skip dark parts** (off by default) jumps over places that are black and silent for more than two seconds. It needs FFmpeg.

## Music

Tracks play one after another without a gap. **Exclusive output** in the sound settings sends music to the device at its own sample rate, unchanged as long as the volume is 100%, the speed is normal and sound processing is off. Other programs are silent meanwhile.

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

## Command line

    blik.exe [options] files and folders

| Option | What it does |
|---|---|
| `--start=1:30` | start the first file from this time: seconds, `m:ss` or `h:mm:ss` |
| `--volume=40` | volume, 0–100 |
| `--speed=1.5` | speed, the nearest one Blik has |
| `--paused`, `--mute`, `--loop`, `--fullscreen` | open paused, muted, on repeat, in full screen |
| `--close` | close when everything has played |
| `--new` | open a new window even if Blik is already running |
| `--` | everything after it is a file name |

Without `--new` the options go to the window that is already open.

## Files Blik keeps

They are stored next to `blik.exe`:

- `blik.ini`: settings;
- `blik-history.txt`: where you stopped in videos longer than 3 minutes, the last 100;
- `blik-recent.txt`: recent files, the last 30;
- `blik-series.txt`: your choices for each series;
- `blik-marks.txt`: your bookmarks; clearing the history leaves them;
- `blik-queue.m3u8`: the last queue;
- `blik-errors.txt`: failures of the player itself, if there were any;
- `blik-old.ini`: settings from before an update.

You can clear the history, recent files and queue in Settings → About. The same page saves settings to a file and loads them on another computer, and copies a system report that helps to sort out a problem. The report has no file names, and nothing is sent anywhere.

## Building

You need Rust with the MSVC toolchain.

    cargo build --release

The result is `target/release/blik.exe`.

`tools/release.ps1` runs the tests and makes the archives: Lite is Blik alone, Full (`-FFmpeg <folder>`) is the same program with FFmpeg next to it. `tools/stress.ps1` checks memory, leaks and damaged files, `tools/compare.ps1` compares Blik with other players. On GitHub the same `release.ps1` runs for every change (`.github/workflows/build.yml`).

`blik.exe --register` adds Blik to Default apps in Windows, and `--unregister` removes it.

## How it is built

Comments in the code are in Russian.

| File in `src` | What it does |
|---|---|
| `own.rs`, `pcm.rs` | main video engine: Windows decoders, own frame queue, clock and sound |
| `mf.rs` | the ready-made Windows engine: music, and video if the main one cannot |
| `look.rs`, `look.hlsl`, `yuv.rs` | colours, HDR, picture settings |
| `fx.rs` | equaliser, even loudness, night mode, stereo from 5.1 and 7.1 |
| `gapless.rs` | how much silence the encoder added to a track |
| `sheet.rs`, `cut.rs`, `dark.rs` | contact sheet, exact cutting, finding dark parts |
| `hard.rs`, `bits.rs`, `h264.rs`, `hevc.rs` | own H.264 and HEVC decoding on the graphics card |
| `demux.rs`, `mkv.rs`, `mp4.rs` | own reading of MKV and MP4, one frame at a time |
| `pics.rs` | picture subtitles |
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
| `app.rs`, `app/` | player state and control, by topic |
| `shell.rs` | taskbar, Windows media panel |
| `report.rs` | error log and system report |
| `gpu.rs` | how busy the video decoder is, for the statistics |
| `register.rs` | adding Blik to Default apps |
| `main.rs` | the window |

## License

[MIT](LICENSE) © 2026 [lredi1337](https://github.com/lredi1337)

You may use, change and share Blik, also in paid products. One condition: keep the copyright line with the author's name and the license text in every copy and in anything built from this code.

The libraries Blik uses are listed in [THIRD-PARTY.md](THIRD-PARTY.md).
