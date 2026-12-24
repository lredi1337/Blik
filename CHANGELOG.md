# Changes

Newest version first. Settings from older versions are kept; the previous `blik.ini` is saved as `blik-old.ini`.

## 1.0.0-rc.1

Release candidate: no new features are planned before 1.0.0, only fixes.

**Playback**
- Zoom into a video with Ctrl and the wheel, drag to move the picture, 0 to go back.
- Skipping parts that are black and silent (off by default, needs FFmpeg).
- What to do when everything has played: start over, close, sleep or shut down, with 30 seconds to cancel.
- Own reading of MKV, WebM and MP4: Windows kept up to ten seconds of the film in memory, Blik reads one frame at a time. A 4K film takes 194 MB instead of 359, a Full HD film with a high bitrate 34 MB instead of 159. Unusual files are still read by Windows.
- MP4 picture and sound are in step: the shift written in the file was ignored, so the picture was usually about 0.06 s late.
- Cut-off and damaged MKV files play and seek further.
- Full HD AV1 no longer loses most of its frames on graphics cards that cannot decode it.

**Sound and subtitles**
- Tracks played through FFmpeg (Ogg, WavPack and others) follow one another without a gap; the silence at the end of Opus tracks is gone.
- Japanese, Korean, Chinese, Arabic, Hebrew and Thai ASS subtitles have the same size and order as in libass; vertical fonts are supported.

**Tools**
- Saving the A–B part exactly on the marked frames: for H.264 and HEVC only the edges are re-encoded.
- Statistics show every audio and subtitle track, profile, bit depth and bitrate.
- Command line options: `--start`, `--volume`, `--speed`, `--paused`, `--mute`, `--loop`, `--fullscreen`, `--close`, `--new`.

**Reliability**
- If another drive appears under the same letter with a different file at the same path, Blik does not play it instead of yours.
- The window no longer freezes when a drive or network folder does not answer.
- The place in the film and the queue are saved every minute, so a crash or power cut loses little.
- Damaged GIF files that claim a giant size no longer close the player.
- Windows libraries are loaded only from the Windows folder, never from the folder of `blik.exe`.
- Shorter texts in 17 languages: some hints did not fit into the settings window.

## 0.2.0

**Playback**
- New video engine: 4K, 60 frames per second and above, less work for the processor.
- Own H.264 and HEVC decoding on the graphics card: about half the memory for Full HD video, and seeking no longer adds to it.
- Rewinding at the very end of a video no longer starts FFmpeg for nothing.
- Picture quality modes, brightness, contrast, saturation, gamma, sharpness, aspect ratio, rotating and mirroring. HDR and 10-bit video get correct colours on ordinary screens.
- 5.1 and 7.1 sound is mixed to stereo by the player itself: 7.1 used to be about four times too quiet.
- Bicubic and Lanczos scaling, smooth 50/60 fields per second for interlaced video, HDR output on HDR screens (not yet tried on a real one).
- 4K60 in VP9 and AV1 plays in the main engine: no lost frames in tests and about 110 MB less memory.
- Stepping back shows exactly the previous frame. FFmpeg playback keeps the original frame times.
- Damaged spots are passed with FFmpeg instead of ending the video.

**Sound**
- Music plays without gaps between tracks: MP3, AAC, FLAC, WAV.
- Ten-band equaliser with ready presets and three of your own; settings of the old five bands carry over.
- Exclusive output (off by default): music goes to the device unchanged, at its own sample rate.
- Even loudness (uses ReplayGain tags too), night mode, clearer speech, channel choice.

**Subtitles**
- ASS drawing compared with libass on 62 cases, the differences found are fixed.
- Subtitles that drift can be lined up at two places, and the corrected file saved next to the video.
- Two subtitle tracks at once, search in lines, more styling. Picture subtitles (Blu-ray, DVD) with FFmpeg.

**Series**
- Remembers the voice track, subtitles, speed and shifts for each series.
- Skips openings and credits by chapters or by your own marks, counts down to the next episode.

**Tools**
- Bookmarks with names on the timeline.
- Saving the A–B part without re-encoding (starts at a keyframe) and a contact sheet of 20 frames; both need FFmpeg.

**Interface**
- Search in settings, three settings profiles, saving settings to a file and loading them.
- Hold the left button or W for 2x speed; middle button, side buttons and wheel can be changed.
- Queue: search, sort, shuffle, previous queue after a restart.
- Windows media panel, taskbar buttons, recent files in the taskbar menu, moving to the next screen.

**Reliability**
- When a drive is disconnected during playback, Blik says so, keeps the place and goes on by itself once the drive is back. Videos played with FFmpeg used to stop without a word.
- When another program takes the audio device for itself, sound returns as soon as the device is free.
- Clear reasons when a file does not open: empty, busy, no permission, drive not connected, damaged.
- Says when a video has no sound because FFmpeg is missing.
- Pauses and keeps the place when the computer goes to sleep.
- Failures are written to `blik-errors.txt` next to the program; a system report can be copied. Nothing is sent anywhere.

## 0.1.0

First public version.
