<#
Готовит файлы для tools\compare.ps1: 60 секунд, 24 кадра, номер кадра записан чёрно-белой
полосой посередине, по краям розовая рамка. Звук тихий. Нужен ffmpeg.

  powershell -ExecutionPolicy Bypass -File tools\clips.ps1 -Out D:\clips
#>
param([Parameter(Mandatory)][string]$Out, [string]$Only = 'fhd.mp4,uhd-hevc10.mkv,av1.mkv,hdr.mkv,ass.mkv,song.mp3,song.flac')
$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory $Out -Force | Out-Null; $Out = (Resolve-Path $Out).Path
$bits = "nullsrc=s=16x1:r=24:d=60,format=gray,geq=lum='if(eq(X,0),255,if(eq(X,15),0,255*mod(floor(N/pow(2,X-1)),2)))',scale=1600:120:flags=neighbor,format=yuv420p[b]"
$film = "testsrc2=s=1920x1080:r=24:d=60,noise=alls=12:allf=t[v];$bits;[v][b]overlay=(W-w)/2:(H-h)/2,drawbox=0:0:iw:ih:color=0xff00ff:t=24"
$tone = @('-f', 'lavfi', '-i', 'anoisesrc=r=48000:d=60:a=0.001:c=pink')
$x264 = @('-c:v', 'libx264', '-preset', 'veryfast', '-crf', '20', '-g', '48', '-pix_fmt', 'yuv420p')
$x265 = @('-c:v', 'libx265', '-preset', 'ultrafast', '-crf', '22', '-pix_fmt', 'yuv420p10le')
function Make($name, $filter, [string[]]$codec) {
    if ($Only -split ',' -notcontains $name) { return }
    $a = @($tone); if ($filter) { $a += @('-filter_complex', "$filter[o]", '-map', '[o]', '-map', '0:a') }
    ffmpeg -v error -y @a @codec "$Out\$name"; if ($LASTEXITCODE) { throw "ffmpeg: $name" }; "$name  $([int]((Get-Item "$Out\$name").Length / 1MB)) MB"
}
Make 'fhd.mp4' $film ($x264 + @('-c:a', 'aac'))
Make 'uhd-hevc10.mkv' "$film,scale=3840:2160:flags=neighbor" ($x265 + @('-x265-params', 'keyint=48:log-level=error', '-c:a', 'aac'))
Make 'av1.mkv' $film @('-c:v', 'libsvtav1', '-preset', '10', '-crf', '35', '-g', '48', '-svtav1-params', 'lp=4', '-c:a', 'aac')
Make 'hdr.mkv' $film ($x265 + @('-color_primaries', 'bt2020', '-color_trc', 'smpte2084', '-colorspace', 'bt2020nc', '-x265-params', 'keyint=48:log-level=error:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:max-cll=1000,400:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50)', '-c:a', 'aac'))
if ($Only -split ',' -contains 'ass.mkv') {
    # Надпись на каждую секунду, с движением и плавным появлением.
    $t = { param($s) '0:{0:00}:{1:00}.00' -f [int][Math]::Floor($s / 60), ($s % 60) }
    $l = @('[Script Info]', 'ScriptType: v4.00+', 'PlayResX: 1920', 'PlayResY: 1080', '', '[V4+ Styles]', 'Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding', 'Style: Default,Arial,64,&H00FFFFFF,&H000000FF,&H00000000,&H64000000,0,0,0,0,100,100,0,0,1,3,2,2,20,20,40,1', '', '[Events]', 'Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text')
    $l += 0..58 | % { "Dialogue: 0,$(& $t $_),$(& $t ($_ + 1)),Default,,0,0,0,,{\fad(200,200)}Line $_"; "Dialogue: 1,$(& $t $_),$(& $t ($_ + 1)),Default,,0,0,0,,{\an8\move(600,80,1300,80)\blur4\t(\frz20)}Sign $_" }
    $tmp = "$Out\clip.ass"; [IO.File]::WriteAllLines($tmp, $l)
    $a = $tone + @('-i', $tmp, '-filter_complex', "$film[o]", '-map', '[o]', '-map', '0:a', '-map', '1:s') + $x264 + @('-c:a', 'aac', '-c:s', 'ass', "$Out\ass.mkv")
    ffmpeg -v error -y @a; if ($LASTEXITCODE) { throw 'ffmpeg: ass.mkv' }; Remove-Item $tmp; 'ass.mkv'
}
Make 'song.mp3' '' @('-b:a', '192k')
Make 'song.flac' '' @()
