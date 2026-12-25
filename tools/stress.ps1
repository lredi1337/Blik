<#
Замеры и стресс-тест Blik. Окна появляются на отдельном скрытом рабочем столе, звук выключен,
настройки установленного плеера не трогаются. Для тестовых файлов нужен ffmpeg в PATH.

  powershell -ExecutionPolicy Bypass -File tools\stress.ps1 -Exe target\release\blik.exe
      -Test memory    память и процессор на разных файлах, на паузе и в свёрнутом окне
      -Test switch    переключения файлов (-Count, обычно 100)
      -Test seek      перемотки обоими движками (-Count, обычно 500)
      -Test tracks    смена озвучки и субтитров (-Count, обычно 100)
      -Test kill      не остаются ли процессы ffmpeg после аварийного закрытия
      -Test broken    повреждённые, обрезанные и пустые файлы
      -Test drive     диск отключили на ходу и вернули, тот же и другой с той же буквой
      -Test long      долгое воспроизведение (-Minutes, обычно 480)
      -Test all       всё, кроме long
Если за компьютером смотрят видео или слушают музыку, проверка ждёт, а начатая останавливается;
долгое воспроизведение ждёт только перед началом. -Anyway: не ждать.
Код выхода 1, если найдена утечка, лишний процесс или плеер закрылся сам.
#>
param([string]$Exe = "$PSScriptRoot\..\target\release\blik.exe", [string]$Test = 'all', [int]$Count = 0, [int]$Minutes = 480, [string]$Media = "$env:TEMP\blik-stress-media", [switch]$Anyway)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\quiet.ps1"
if (!$Anyway) { Wait-Quiet }
# Плееры и ffmpeg наследуют низкий приоритет: обычным программам они уступают.
(Get-Process -Id $PID).PriorityClass = 'BelowNormal'
function Mind { if (!$Anyway -and $Test -ne 'long') { Stop-IfUsed } }
Add-Type @'
using System;using System.Text;using System.Threading;using System.Runtime.InteropServices;
public class Bk{
const string N="BlikStress";
[StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)]struct SI{public int cb;public string r,desk,title;public int x,y,cx,cy,cc,cr,fa,flags;public short show,r2;public IntPtr p,i,o,e;}
[StructLayout(LayoutKind.Sequential)]struct PI{public IntPtr p,t;public int pid,tid;}
[StructLayout(LayoutKind.Sequential)]struct MC{public uint cb,pf;public UIntPtr pws,ws,a,b,c,d,pg,ppg,priv,pvtws;public ulong shared;}
delegate bool EP(IntPtr h,IntPtr l);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr CreateDesktopW(string n,IntPtr d,IntPtr m,int f,uint a,IntPtr s);
[DllImport("user32.dll")]static extern bool EnumDesktopWindows(IntPtr d,EP p,IntPtr l);
[DllImport("user32.dll")]static extern int GetWindowThreadProcessId(IntPtr h,out int pid);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern int GetClassNameW(IntPtr h,StringBuilder s,int n);
[DllImport("user32.dll")]static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll")]static extern bool SetThreadDesktop(IntPtr d);
[DllImport("user32.dll")]static extern int GetGuiResources(IntPtr p,int f);
[DllImport("kernel32.dll",CharSet=CharSet.Unicode)]static extern bool CreateProcessW(string a,StringBuilder c,IntPtr p,IntPtr t,bool i,uint f,IntPtr e,string d,ref SI s,out PI o);
[DllImport("kernel32.dll")]static extern IntPtr OpenProcess(uint a,bool i,int p);
[DllImport("kernel32.dll")]static extern bool CloseHandle(IntPtr h);
[DllImport("psapi.dll")]static extern bool GetProcessMemoryInfo(IntPtr h,ref MC c,uint n);
static IntPtr desk=CreateDesktopW(N,IntPtr.Zero,IntPtr.Zero,0,0x10000000,IntPtr.Zero);
public static int Start(string c){if(desk==IntPtr.Zero)throw new Exception("desktop");var s=new SI();s.cb=Marshal.SizeOf(typeof(SI));s.desk=N;PI o;if(!CreateProcessW(null,new StringBuilder(c),IntPtr.Zero,IntPtr.Zero,false,0,IntPtr.Zero,null,ref s,out o))throw new Exception("start "+Marshal.GetLastWin32Error());CloseHandle(o.p);CloseHandle(o.t);return o.pid;}
public static bool Post(int pid,uint m,long w,long l){bool r=false;var t=new Thread(()=>{SetThreadDesktop(desk);EnumDesktopWindows(desk,(h,x)=>{int p;GetWindowThreadProcessId(h,out p);var c=new StringBuilder(99);GetClassNameW(h,c,99);if(p==pid&&c.ToString()=="BlikWindow"){r=PostMessage(h,m,(IntPtr)w,(IntPtr)l);return false;}return true;},IntPtr.Zero);});t.Start();t.Join();return r;}
public static double[] Mem(int pid){var h=OpenProcess(0x1000,false,pid);if(h==IntPtr.Zero)return new double[4];var c=new MC();c.cb=(uint)Marshal.SizeOf(typeof(MC));GetProcessMemoryInfo(h,ref c,c.cb);var r=new double[]{c.pvtws.ToUInt64()/1048576.0,c.priv.ToUInt64()/1048576.0,GetGuiResources(h,0),GetGuiResources(h,1)};CloseHandle(h);return r;}
}
'@
$script:bad = 0
$box = Join-Path $env:TEMP "blik-stress-$PID"; New-Item -ItemType Directory $box | Out-Null
Copy-Item $Exe "$box\blik.exe"
function Ini { Mind; [IO.File]::WriteAllText("$box\blik.ini", "volume=0`nw=1280`nh=760`nmax=0`nlanguage=en`none_window=0`nresume=0`nnext=0`n") }
function Play($f) { Ini; $q = [Bk]::Start("`"$box\blik.exe`" `"$f`""); Start-Sleep 3; $q }
function Key($q, $k) { Mind; [void][Bk]::Post($q, 0x100, $k, 0) }
function Alive($q) { [bool](Get-Process -Id $q -EA 0) }
function Kids($q) { @(Get-CimInstance Win32_Process -Filter "ParentProcessId=$q" | ? Name -match '^ff') }
function Now($q) { $m = [Bk]::Mem($q); $g = Get-Process -Id $q; [pscustomobject]@{ ram = $m[0]; commit = $m[1]; gdi = $m[2]; user = $m[3]; handles = $g.HandleCount; threads = $g.Threads.Count; cpu = $g.CPU } }
# Рабочие буферы то есть, то нет, поэтому берём меньший из трёх замеров.
function Calm($q) { @(1..3 | % { if ($_ -gt 1) { Start-Sleep 1 }; if (Alive $q) { Now $q } }) | sort commit | select -First 1 }
function Line($n, $q, $sec = 3) {
    # Процессор считаем вместе с ffmpeg: для пользователя это одна нагрузка.
    $k = @(Kids $q); $all = @($q) + @($k | % { $_.ProcessId }); $c0 = (($all | % { (Get-Process -Id $_ -EA 0).CPU }) | measure -Sum).Sum; $t = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep $sec
    $c1 = (($all | % { (Get-Process -Id $_ -EA 0).CPU }) | measure -Sum).Sum; $s = Now $q; $ff = ($k | % { [Bk]::Mem($_.ProcessId)[0] } | measure -Sum).Sum
    '{0,-26} ram {1,6:n1}  commit {2,6:n1}  ffmpeg {3,6:n1} ({4})  cpu {5,5:n1}%  handles {6}  threads {7}' -f $n, $s.ram, $s.commit, $ff, $k.Count, (($c1 - $c0) / $t.Elapsed.TotalSeconds * 100), $s.handles, $s.threads
}
function Fail($t) { $script:bad++; "  FAIL: $t" }
# Утечка: рост между серединой и концом. Начало не считаем: там плеер ещё набирает рабочие буферы.
function Judge($n, $a, $b, $count = 0) {
    if (!$b) { return Fail "$n - the player closed" }
    '{0}: ram {1:n1} -> {2:n1}, commit {3:n1} -> {4:n1}, handles {5} -> {6}, threads {7} -> {8}, gdi {9} -> {10}, user {11} -> {12}' -f $n, $a.ram, $b.ram, $a.commit, $b.commit, $a.handles, $b.handles, $a.threads, $b.threads, $a.gdi, $b.gdi, $a.user, $b.user
    if ($b.commit - $a.commit -gt 15) { Fail "$n - memory grows" }
    # Windows сама теряет 2-4 объекта на каждое открытие MKV и WebM: это не наш рост.
    if ($b.handles - $a.handles -gt 60 + $count) { Fail "$n - handles grow" }
    if ($b.threads - $a.threads -gt 12) { Fail "$n - threads grow" }
}
function End($q) { Stop-Process -Id $q -Force -EA 0; Start-Sleep -Milliseconds 400 }
function Repeat($n, $q, $count, $what, $rest = 3) {
    $mid = $null
    foreach ($i in 1..$count) {
        & $what $i
        if ($i -eq [int]($count / 2)) { Start-Sleep $rest; if (Alive $q) { $mid = Calm $q } }
        if (!(Alive $q)) { return Fail "$n - closed at step $i" }
        if ($i % 20 -eq 0) { $k = @(Kids $q).Count; if ($k -gt 12) { Fail "$n - $k ffmpeg processes at once" } }
    }
    Start-Sleep $rest; Judge "$n x$count" $mid (Calm $q) $count
}
function Media {
    New-Item -ItemType Directory "$Media\mix" -Force | Out-Null
    $m = @(
        @('hd.mp4', '-f lavfi -i testsrc2=s=1920x1080:r=30 -f lavfi -i sine=r=48000 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -b:v 10M -g 60 -c:a aac'),
        @('4k10.mkv', '-f lavfi -i testsrc2=s=3840x2160:r=30 -f lavfi -i sine=r=48000 -c:v libx265 -preset ultrafast -x265-params log-level=none -pix_fmt yuv420p10le -b:v 20M -g 60 -c:a aac'),
        @('ff60.mkv', '-f lavfi -i testsrc2=s=1920x1080:r=60 -f lavfi -i sine=r=48000 -c:v ffv1 -c:a flac'),
        @('tracks.mkv', '-f lavfi -i testsrc2=s=1280x720:r=24 -f lavfi -i sine=440:r=48000 -f lavfi -i sine=660:r=48000 -f srt -i "{0}" -f srt -i "{0}" -map 0 -map 1 -map 2 -map 3 -map 4 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -g 48 -c:a:0 aac -c:a:1 ac3 -c:s srt -metadata:s:a:0 language=eng -metadata:s:a:1 language=rus -metadata:s:s:0 language=eng -metadata:s:s:1 language=rus')
    )
    $srt = "$Media\s.srt"; if (!(Test-Path $srt)) { try { [IO.File]::WriteAllText($srt, ((1..40 | % { "$_`n00:00:{0:00},000 --> 00:00:{0:00},700`nLine $_`n" -f $_ }) -join "`n")) } catch { Start-Sleep 1 } }
    foreach ($x in $m) {
        $o = "$Media\$($x[0])"; if (Test-Path $o) { continue }
        # Десять секунд считаем, остальное повторяем без пересжатия: так быстрее.
        $len = $(if ($x[0] -eq 'tracks.mkv') { 60 } else { 10 }); $part = "$Media\part-$($x[0])"
        cmd /c ("ffmpeg -v error -nostdin -y $($x[1] -f $srt) -t $len `"$part`""); if ($LASTEXITCODE) { throw "ffmpeg: $($x[0])" }
        if ($len -eq 60) { Move-Item $part $o } else { cmd /c "ffmpeg -v error -nostdin -y -stream_loop $(if($x[0] -eq 'ff60.mkv'){2}else{17}) -i `"$part`" -c copy `"$o`""; Remove-Item $part }
    }
    $k = 0
    foreach ($a in '-i "{0}\hd.mp4" -t 20 -c copy {1}.mp4', '-i "{0}\tracks.mkv" -map 0 -c copy {1}.mkv', '-f lavfi -i testsrc2=s=1280x720:r=25 -t 15 -c:v libvpx-vp9 -deadline realtime -cpu-used 8 {1}.webm', '-f lavfi -i testsrc2=s=720x576:r=25 -t 15 -c:v mpeg2video {1}.mpg', '-f lavfi -i sine -t 30 {1}.mp3', '-f lavfi -i sine -t 30 {1}.flac',
        '-f lavfi -i testsrc2=s=4000x3000 -frames:v 1 {1}.jpg', '-f lavfi -i testsrc2=s=1600x900 -frames:v 1 {1}.png', '-f lavfi -i testsrc2=s=1600x900 -frames:v 1 {1}.tga', '-f lavfi -i testsrc2=s=320x240:r=10 -t 3 {1}.gif') {
        $k++; $o = '"' + "$Media\mix\$('{0:00}' -f $k)" + '"'
        if (!(Get-ChildItem "$Media\mix" -Filter "$('{0:00}' -f $k).*")) { cmd /c ('ffmpeg -v error -nostdin -y ' + ($a -f $Media, "$Media\mix\$('{0:00}' -f $k)")); if ($LASTEXITCODE) { throw "ffmpeg: $a" } }
    }
}
$left = @()
try {
    Media
    $run = $(if ($Test -eq 'all') { 'memory', 'switch', 'seek', 'tracks', 'kill', 'broken', 'drive' } else { , $Test })
    foreach ($t in $run) {
        "== $t"
        switch ($t) {
            memory {
                # Первой программе на новом столе Windows приписывает языковую панель (2 МБ): пусть это будет не плеер.
                if (!$anchor) { $anchor = [Bk]::Start("$env:WINDIR\System32\charmap.exe"); Start-Sleep 1 }
                foreach ($f in 'mix\07.jpg', 'mix\05.mp3', 'hd.mp4', '4k10.mkv', 'ff60.mkv') {
                    $q = Play "$Media\$f"; $left += $q; Start-Sleep 3; Line "$f" $q
                    if ($f -notmatch 'jpg') { Key $q 0x20; Start-Sleep 5; Line "  paused" $q; Key $q 0x20; Start-Sleep 1 }
                    [void][Bk]::Post($q, 0x112, 0xF020, 0); Start-Sleep 4; Line "  minimized" $q; End $q
                }
            }
            switch {
                $q = Play "$Media\mix\01.mp4"; $left += $q; $n = $(if ($Count) { $Count } else { 100 })
                Repeat 'switch' $q $n { param($i) Key $q 0x22; Start-Sleep -Milliseconds $(if ($i % 5) { 350 } else { 60 }) }
                End $q
            }
            seek {
                $n = $(if ($Count) { $Count } else { 500 })
                foreach ($f in 'hd.mp4', 'ff60.mkv') {
                    $q = Play "$Media\$f"; $left += $q
                    Repeat "seek $f" $q $n { param($i) Key $q $(if ([int](($i - 1) / 5) % 2) { 0x25 } else { 0x27 }); Start-Sleep -Milliseconds 60 }
                    End $q
                }
            }
            tracks {
                $q = Play "$Media\tracks.mkv"; $left += $q; $n = $(if ($Count) { $Count } else { 100 })
                Repeat 'tracks' $q $n { param($i) Key $q $(if ($i % 2) { 0x41 } else { 0x53 }); Start-Sleep -Milliseconds 200; if ($i % 40 -eq 0) { Key $q 0x24 } }
                End $q
            }
            kill {
                foreach ($f in 'ff60.mkv', 'tracks.mkv') {
                    $q = Play "$Media\$f"; $left += $q; if ($f -eq 'tracks.mkv') { Key $q 0x53; Key $q 0x41; Start-Sleep 1 }
                    $k = @(Kids $q | % { $_.ProcessId }); Stop-Process -Id $q -Force; Start-Sleep 2
                    $o = @($k | ? { $_ -and (Get-Process -Id $_ -EA 0 | ? Name -match '^ff') }); "$f : $($k.Count) ffmpeg before, $($o.Count) after"
                    if ($o.Count) { Fail "ffmpeg is left behind"; $o | % { Stop-Process -Id $_ -Force } }
                }
            }
            broken {
                $b = "$Media\broken"; New-Item -ItemType Directory $b -Force | Out-Null; $rnd = New-Object Random 7
                # Недописанный файл, файл с испорченной серединой, случайные байты и пустой.
                foreach ($f in Get-ChildItem "$Media\mix" -File) {
                    if (Test-Path "$b\zero-$($f.Name)") { continue }
                    $x = [IO.File]::ReadAllBytes($f.FullName); $n = $x.Length; $j = New-Object byte[] 200000; $rnd.NextBytes($j)
                    [IO.File]::WriteAllBytes("$b\half-$($f.Name)", $x[0..[int]($n / 2)])
                    [Array]::Copy($j, 0, $x, [int]($n / 3), [int][Math]::Min(60000, $n / 10)); [IO.File]::WriteAllBytes("$b\hole-$($f.Name)", $x)
                    [IO.File]::WriteAllBytes("$b\junk-$($f.Name)", $j); [IO.File]::WriteAllBytes("$b\zero-$($f.Name)", @())
                }
                $n = 0
                foreach ($f in Get-ChildItem $b -File) {
                    $n++; Ini; $q = [Bk]::Start("`"$box\blik.exe`" `"$($f.FullName)`""); $left += $q; Start-Sleep -Milliseconds 1800
                    # Перемотка вперёд, назад и в начало.
                    foreach ($k in 0x27, 0x27, 0x25, 0x24) { Key $q $k; Start-Sleep -Milliseconds 150 }; Start-Sleep -Milliseconds 500
                    if (!(Alive $q)) { Fail "$($f.Name) - the player closed" } elseif ((Now $q).ram -gt 900) { Fail "$($f.Name) - too much memory" }
                    End $q
                }
                "$n damaged files"; if (Test-Path "$box\blik-errors.txt") { Fail 'errors in the log'; Get-Content "$box\blik-errors.txt" }
            }
            drive {
                # Буква диска через subst: её можно убрать на ходу. Играющий файл плеер держит открытым,
                # а оборванный отпускает, по этому и видно, что происходит.
                $l = 'R:', 'Q:', 'P:', 'O:', 'N:' | ? { !(Test-Path "$_\") } | select -First 1
                $d = "$Media\drive"; New-Item -ItemType Directory "$d\one", "$d\two" -Force | Out-Null
                Copy-Item "$Media\hd.mp4" "$d\one\v.mp4" -Force; Copy-Item "$Media\mix\01.mp4" "$d\two\v.mp4" -Force
                function Held($f) { try { [IO.File]::Open($f, 'Open', 'Read', 'None').Dispose(); $false } catch { $true } }
                foreach ($c in 'same', 'other', 'start') {
                    $lock = $null; subst $l "$d\one"
                    try {
                        Ini; $q = [Bk]::Start("`"$box\blik.exe`" `"$l\v.mp4`""); $left += $q; Start-Sleep -Milliseconds $(if ($c -eq 'start') { 250 } else { 5000 })
                        # Чтение обрывается сразу: файл заперт, буквы нет.
                        $lock = [IO.File]::Open("$d\one\v.mp4", 'Open', 'Read', 'ReadWrite'); $lock.Lock(0, $lock.Length); subst $l /d; Start-Sleep 9
                        $lock.Dispose(); $lock = $null
                        if (Held "$d\one\v.mp4") { Fail "drive $c - still reads the lost file" }
                        $back = $(if ($c -eq 'other') { 'two' } else { 'one' }); subst $l "$d\$back"; [void][Bk]::Post($q, 0x219, 0x8000, 0); Start-Sleep 4
                        $on = Held "$d\$back\v.mp4"
                        if ($c -eq 'same' -and !$on) { Fail 'drive same - did not go on by itself' }
                        if ($c -eq 'other' -and $on) { Fail 'drive other - opened a different video by itself' }
                        if (!$on) { Key $q 0x20; Start-Sleep 3; if (!(Held "$d\$back\v.mp4")) { Fail "drive $c - Space does not play" } }
                        if (Alive $q) { "drive $c : went on by itself: $on" } else { Fail "drive $c - the player closed" }
                    } finally { if ($lock) { $lock.Dispose() }; subst $l /d 2>$null | Out-Null; End $q }
                }
            }
            long {
                $q = Play "$Media\hd.mp4"; $left += $q; Key $q 0x4C; Start-Sleep 60; $a = Now $q; $end = (Get-Date).AddMinutes($Minutes)
                while ((Get-Date) -lt $end -and (Alive $q)) { Start-Sleep ([Math]::Min(600, [Math]::Max(1, ($end - (Get-Date)).TotalSeconds))); if (Alive $q) { "$(Get-Date -f HH:mm) $(Line 'long' $q)" } }
                if (Alive $q) { Judge "long $Minutes min" $a (Now $q) } else { Fail 'long - the player closed' }
                End $q
            }
            default { throw "unknown test: $t" }
        }
    }
} finally {
    if ($anchor) { Stop-Process -Id $anchor -Force -EA 0 }
    foreach ($q in $left) { $p = Get-Process -Id $q -EA 0; if ($p -and $p.Path -eq "$box\blik.exe") { Stop-Process -Id $q -Force } }
    Start-Sleep -Milliseconds 500; Remove-Item -Recurse -Force $box -EA 0
}
if ($script:bad) { "$($script:bad) problem(s) found"; exit 1 } else { 'OK' }
