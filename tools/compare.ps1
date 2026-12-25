<#
Сравнение разных плееров в одинаковых условиях. Окна появляются на отдельном скрытом
рабочем столе и одного размера. Настройки установленных плееров не меняются: MPC-HC и MPC-BE
запускаются из временной копии (вывод и декодеры как у вас, а с ключом -Clean как у только
что поставленного), mpv и VLC не читают настройки вовсе.

  powershell -ExecutionPolicy Bypass -File tools\compare.ps1 -Exe target\release\blik.exe -File video.mp4
      -Players  кого сравнивать: blik,mpc-hc,mpc-be,vlc,mpv. Кого нет на компьютере, тот пропускается
      -Dirs     где ещё искать плееры: папки через запятую
      -Runs     сколько раз запускать каждого (в таблице средний результат)
      -Seeks    сколько перемоток между замерами. Все плееры идут на одни и те же места
      -Shots    папка для снимка каждого плеера
      -Visible  на обычном рабочем столе. Нужно MPC: на скрытом он декодирует, но картинку
                не выводит, и столбцы frame ms, frames и picture для него пусты
Память считается вместе с дочерними процессами.
  ram       то, что показывает Диспетчер задач (Private Working Set)
  commit    всё, что программа попросила у Windows (Private Bytes)
  gpu mem   видеопамять. У встроенной видеокарты это та же оперативная, и часть её уже вошла в ram
  took      на сколько меньше свободной памяти стало у всей системы: самая честная мера, но
            на неё влияют и чужие программы, поэтому сравнивайте несколько запусков
Файл из tools\clips.ps1 несёт номер кадра прямо в картинке. По нему скрипт сам проверяет, что
плеер играет (frames: сколько разных кадров он показал из положенных), куда попала перемотка и
какого размера картинка. С обычным файлом эти столбцы пусты. Берите файл без звука или с тихим.
#>
param([string]$Exe = "$PSScriptRoot\..\target\release\blik.exe", [Parameter(Mandatory)][string]$File, [string]$Players = 'blik,mpc-hc,mpc-be,vlc,mpv', [string]$Dirs = '', [switch]$Anyway, [int]$Runs = 1, [int]$Seeks = 15, [int]$Fps = 24, [int]$Warm = 5, [switch]$Clean, [switch]$Visible, [string]$Shots = '')
$ErrorActionPreference = 'Stop'
Add-Type -ReferencedAssemblies System.Drawing @'
using System;using System.Collections.Generic;using System.Diagnostics;using System.Drawing;using System.Drawing.Imaging;using System.Text;using System.Threading;using System.Runtime.InteropServices;
public class Cp{
const string N="BlikCompare";
[StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)]struct SI{public int cb;public string r,desk,title;public int x,y,cx,cy,cc,cr,fa,flags;public short show,r2;public IntPtr p,i,o,e;}
[StructLayout(LayoutKind.Sequential)]struct PI{public IntPtr p,t;public int pid,tid;}
[StructLayout(LayoutKind.Sequential)]struct RC{public int L,T,R,B;}
[StructLayout(LayoutKind.Sequential)]struct MC{public uint cb,pf;public UIntPtr pws,ws,a,b,c,d,pg,ppg,priv,pvtws;public ulong shared;}
delegate bool EP(IntPtr h,IntPtr l);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr CreateDesktopW(string n,IntPtr d,IntPtr m,int f,uint a,IntPtr s);
[DllImport("user32.dll")]static extern bool EnumDesktopWindows(IntPtr d,EP p,IntPtr l);
[DllImport("user32.dll")]static extern int GetWindowThreadProcessId(IntPtr h,out int pid);
[DllImport("user32.dll")]static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")]static extern bool GetWindowRect(IntPtr h,out RC r);
[DllImport("user32.dll")]static extern bool PostMessage(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll")]static extern bool SetWindowPos(IntPtr h,IntPtr a,int x,int y,int w,int g,uint f);
[DllImport("user32.dll")]static extern bool SetThreadDesktop(IntPtr d);
[DllImport("user32.dll")]static extern IntPtr GetWindow(IntPtr h,uint c);
[DllImport("kernel32.dll",CharSet=CharSet.Unicode)]static extern bool CreateProcessW(string a,StringBuilder c,IntPtr p,IntPtr t,bool i,uint f,IntPtr e,string d,ref SI s,out PI o);
[DllImport("kernel32.dll")]static extern IntPtr OpenProcess(uint a,bool i,int p);
[DllImport("kernel32.dll")]static extern bool CloseHandle(IntPtr h);
[DllImport("psapi.dll")]static extern bool GetProcessMemoryInfo(IntPtr h,ref MC c,uint n);
[DllImport("user32.dll")]static extern IntPtr GetThreadDesktop(int t);
[DllImport("kernel32.dll")]static extern int GetCurrentThreadId();
static string where=N;static IntPtr desk;
public static void Open(bool visible){if(visible){where=null;desk=GetThreadDesktop(GetCurrentThreadId());}else desk=CreateDesktopW(N,IntPtr.Zero,IntPtr.Zero,0,0x10000000,IntPtr.Zero);}
public static int Start(string c){if(desk==IntPtr.Zero)throw new Exception("desktop");var s=new SI();s.cb=Marshal.SizeOf(typeof(SI));s.desk=where;PI o;if(!CreateProcessW(null,new StringBuilder(c),IntPtr.Zero,IntPtr.Zero,false,0,IntPtr.Zero,null,ref s,out o))throw new Exception("start "+Marshal.GetLastWin32Error());CloseHandle(o.p);CloseHandle(o.t);return o.pid;}
// Самое большое видимое окно программы; w>0: сделать его такого размера.
public static string Win(int pid,uint m,long w,long l,int sw,int sh){string res="";var t=new Thread(()=>{SetThreadDesktop(desk);IntPtr best=IntPtr.Zero;long area=0;EnumDesktopWindows(desk,(h,x)=>{int p;GetWindowThreadProcessId(h,out p);RC r;if(p==pid&&IsWindowVisible(h)&&GetWindowRect(h,out r)){long a=(long)(r.R-r.L)*(r.B-r.T);if(a>area){area=a;best=h;}}return true;},IntPtr.Zero);if(best==IntPtr.Zero)return;if(sw>0)SetWindowPos(best,IntPtr.Zero,40,40,sw,sh,0x14);if(m!=0)PostMessage(best,m,(IntPtr)w,(IntPtr)l);RC q;GetWindowRect(best,out q);res=(q.R-q.L)+"x"+(q.B-q.T);});t.Start();t.Join();return res;}
[DllImport("user32.dll")]static extern bool PrintWindow(IntPtr h,IntPtr dc,uint f);
[DllImport("user32.dll",CharSet=CharSet.Unicode)]static extern IntPtr CreateWindowExW(uint x,string c,string n,uint s,int a,int b,int w,int h,IntPtr p,IntPtr m,IntPtr i,IntPtr l);
[DllImport("user32.dll")]static extern int GetMessageW(out MSG m,IntPtr h,uint a,uint b);
[DllImport("user32.dll")]static extern IntPtr DispatchMessageW(ref MSG m);
[DllImport("user32.dll")]static extern IntPtr SendMessageTimeoutW(IntPtr h,uint m,IntPtr w,ref CD l,uint f,uint t,out IntPtr r);
[DllImport("kernel32.dll")]static extern bool GlobalMemoryStatusEx(ref MS m);
[StructLayout(LayoutKind.Sequential)]struct MSG{public IntPtr h;public uint m;public IntPtr w,l;public uint t;public int x,y;}
[StructLayout(LayoutKind.Sequential)]struct CD{public IntPtr id;public int n;public IntPtr p;}
[StructLayout(LayoutKind.Sequential)]struct MS{public uint n,l;public ulong a,free,c,d,e,f,g;}
public static double Free(){var m=new MS();m.n=64;GlobalMemoryStatusEx(ref m);return m.free/1048576.0;}
static IntPtr Big(int pid){IntPtr best=IntPtr.Zero;long area=0;EnumDesktopWindows(desk,(h,x)=>{int p;GetWindowThreadProcessId(h,out p);RC r;if(p==pid&&IsWindowVisible(h)&&GetWindowRect(h,out r)){long a=(long)(r.R-r.L)*(r.B-r.T);if(a>area){area=a;best=h;}}return true;},IntPtr.Zero);return area>40000?best:IntPtr.Zero;}
// Окно-хозяин: MPC слушает команды только от того, чьё окно назвали ему в /slave.
delegate IntPtr WP(IntPtr h,uint m,IntPtr w,IntPtr l);
[DllImport("user32.dll")]static extern IntPtr SetWindowLongPtrW(IntPtr h,int n,WP p);
[DllImport("user32.dll")]static extern IntPtr DefWindowProcW(IntPtr h,uint m,IntPtr w,IntPtr l);
static WP hear=(h,m,w,l)=>{if(m==0x4A){var c=(CD)Marshal.PtrToStructure(l,typeof(CD));if((uint)(long)c.id==0x50000007)double.TryParse(Marshal.PtrToStringUni(c.p),System.Globalization.NumberStyles.Float,System.Globalization.CultureInfo.InvariantCulture,out place);return (IntPtr)1;}return DefWindowProcW(h,m,w,l);};
static double place=-1;
// Где плеер находится по его собственным словам, в секундах.
public static double Place(int pid){place=-1;Tell(pid,0xA0003004,"");for(int i=0;i<20&&place<0;i++)Thread.Sleep(10);return place;}
static IntPtr host;public static long Host(){if(host==IntPtr.Zero){var ok=new ManualResetEvent(false);var t=new Thread(()=>{SetThreadDesktop(desk);host=CreateWindowExW(0,"Static","",0,0,0,0,0,(IntPtr)(-3),IntPtr.Zero,IntPtr.Zero,IntPtr.Zero);SetWindowLongPtrW(host,-4,hear);ok.Set();MSG m;while(GetMessageW(out m,IntPtr.Zero,0,0)>0)DispatchMessageW(ref m);});t.IsBackground=true;t.Start();ok.WaitOne();}return (long)host;}
public static void Tell(int pid,uint id,string s){var t=new Thread(()=>{SetThreadDesktop(desk);var h=Big(pid);var c=new CD();c.id=(IntPtr)(long)id;c.n=(s.Length+1)*2;c.p=Marshal.StringToHGlobalUni(s);IntPtr r;SendMessageTimeoutW(h,0x4A,host,ref c,2,2000,out r);Marshal.FreeHGlobal(c.p);});t.Start();t.Join();}
public class Seen{public double at;public int frame=-1,w,h;}
[DllImport("user32.dll")]static extern bool EnumChildWindows(IntPtr h,EP p,IntPtr l);
// Картинку иногда рисует дочернее окно, которого нет на снимке главного: снимаем его отдельно.
static IntPtr Pane(IntPtr h){IntPtr best=IntPtr.Zero;long area=0;EnumChildWindows(h,(c,x)=>{RC r;if(IsWindowVisible(c)&&GetWindowRect(c,out r)){long a=(long)(r.R-r.L)*(r.B-r.T);if(a>=area){area=a;best=c;}}return true;},IntPtr.Zero);return area>40000?best:IntPtr.Zero;}
static bool Pink(byte[] b,int i){return b[i]>70&&b[i+2]>70&&b[i+1]*2<b[i]&&b[i+1]*2<b[i+2];}
// Номер кадра и размер картинки: рамка видео розовая, посередине полоса из 16 клеток.
static Seen Read(IntPtr h,string save){var s=new Seen();RC r;if(!GetWindowRect(h,out r))return s;int w=r.R-r.L,g=r.B-r.T;if(w<200||g<150)return s;
using(var m=new Bitmap(w,g,PixelFormat.Format32bppRgb)){using(var q=Graphics.FromImage(m)){var dc=q.GetHdc();PrintWindow(h,dc,2);q.ReleaseHdc(dc);}if(!string.IsNullOrEmpty(save))m.Save(save);
var d=m.LockBits(new Rectangle(0,0,w,g),ImageLockMode.ReadOnly,PixelFormat.Format32bppRgb);var b=new byte[d.Stride*g];Marshal.Copy(d.Scan0,b,0,b.Length);m.UnlockBits(d);int st=d.Stride;
int y=g*2/5,l=-1,e=-1;for(int x=0;x<w;x++)if(Pink(b,y*st+x*4)){if(l<0)l=x;e=x;}if(l<0||e-l<100)return s;
int c=l+3,t=-1,u=-1;for(int k=0;k<g;k++)if(Pink(b,k*st+c*4)){if(t<0)t=k;u=k;}if(u-t<60)return s;s.w=e-l+1;s.h=u-t+1;
int n=0,mid=(t+u)/2;for(int k=0;k<16;k++){int x=l+(int)(s.w*(160+100*(k+0.5))/1920);int v=b[mid*st+x*4+1];if(k==0&&v<100||k==15&&v>100)return s;if(k>0&&k<15&&v>100)n|=1<<(k-1);}s.frame=n;}return s;}
// Смотрит на окно плеера ms миллисекунд; stop: до первого читаемого кадра между a и b.
public static List<Seen> Watch(int pid,int ms,bool stop,int a,int b,string save){var res=new List<Seen>();var t=new Thread(()=>{SetThreadDesktop(desk);var c=Stopwatch.StartNew();while(c.ElapsedMilliseconds<ms){var h=Big(pid);if(h!=IntPtr.Zero){double at=c.Elapsed.TotalMilliseconds;var s=Read(h,save);if(s.frame<0){var c2=Pane(h);if(c2!=IntPtr.Zero){var s2=Read(c2,string.IsNullOrEmpty(save)?null:save+".pane.png");if(s2.frame>=0)s=s2;}}s.at=at;save=null;res.Add(s);if(stop&&s.frame>=a&&s.frame<=b)break;}Thread.Sleep(3);}});t.Start();t.Join();return res;}
// То же в несколько потоков: один снимок ждёт около 40 мс, а кадры меняются так же часто.
public static List<Seen> Burst(int pid,int ms,string save){var all=new List<Seen>();var ts=new List<Thread>();for(int i=0;i<4;i++){string f=i==0?save:null;var t=new Thread(()=>{var v=Watch(pid,ms,false,0,0,f);lock(all)all.AddRange(v);});t.Start();ts.Add(t);Thread.Sleep(10);}foreach(var t in ts)t.Join();return all;}
public static double[] Mem(int pid){var h=OpenProcess(0x1000,false,pid);if(h==IntPtr.Zero)return new double[2];var c=new MC();c.cb=(uint)Marshal.SizeOf(typeof(MC));GetProcessMemoryInfo(h,ref c,c.cb);CloseHandle(h);return new double[]{c.pvtws.ToUInt64()/1048576.0,c.priv.ToUInt64()/1048576.0};}
}
'@
[Cp]::Open($Visible)
$File = (Resolve-Path $File).Path
$box = Join-Path $env:TEMP "blik-compare-$PID"; New-Item -ItemType Directory $box | Out-Null
$look = @($Dirs -split ',' | ? { $_ }) + @("${env:ProgramFiles(x86)}\K-Lite Codec Pack\MPC-HC64", "$env:ProgramFiles\MPC-HC", "$env:ProgramFiles\MPC-BE", "$env:ProgramFiles\MPC-BE x64", "$env:ProgramFiles\VideoLAN\VLC", "$env:ProgramFiles\mpv")
function Find($n) { $look | % { Join-Path $_ $n } | ? { Test-Path $_ } | select -First 1 }
function Tree($q) { $all = @(Get-CimInstance Win32_Process | select ProcessId, ParentProcessId, Name); $r = @($q); for ($i = 0; $i -lt $r.Count; $i++) { $r += @($all | ? { $_.ParentProcessId -eq $r[$i] -and $_.Name -ne 'conhost.exe' -and $r -notcontains $_.ProcessId } | % { [int]$_.ProcessId }) }; $r }
function Gpu($t) {
    $g = [pscustomobject]@{ mem = 0.0; load = 0.0 }
    $c = (Get-Counter (@($t | % { "\GPU Process Memory(pid_$($_)_*)\Local Usage"; "\GPU Process Memory(pid_$($_)_*)\Non Local Usage"; "\GPU Engine(pid_$($_)_*)\Utilization Percentage" })) -EA 0).CounterSamples
    foreach ($x in $c) { if ($x.Path -like '*utilization*') { $g.load += $x.CookedValue } else { $g.mem += $x.CookedValue / 1MB } }; $g
}
function Free { @(1..9 | % { [Cp]::Free(); Start-Sleep -Milliseconds 60 } | sort)[4] }
function Cpu($t) { ($t | % { (Get-Process -Id $_ -EA 0).CPU } | measure -Sum).Sum }
# Средний из трёх замеров: рабочие буферы то есть, то нет.
function Weigh($t) { $v = @(1..3 | % { $r = 0; $c = 0; $t | % { $m = [Cp]::Mem($_); $r += $m[0]; $c += $m[1] }; [pscustomobject]@{ ram = $r; commit = $c }; Start-Sleep -Milliseconds 400 }); [pscustomobject]@{ ram = ($v.ram | sort)[1]; commit = ($v.commit | sort)[1] } }
function Pipe($s) { $p = New-Object IO.Pipes.NamedPipeClientStream '.', "blik-cmp-$PID", 'Out'; $p.Connect(2000); $b = [Text.Encoding]::UTF8.GetBytes("$s`n"); $p.Write($b, 0, $b.Length); $p.Dispose() }
$port = 42000 + $PID % 2000
function Rc($s) { if (!$script:tcp) { $script:tcp = New-Object Net.Sockets.TcpClient '127.0.0.1', $port }; $b = [Text.Encoding]::ASCII.GetBytes("$s`n"); $script:tcp.GetStream().Write($b, 0, $b.Length) }
# Копия с файлом настроек рядом: так эти плееры не пишут в настройки человека. Сами настройки
# (вывод и декодеры) берём его: с пустыми MPC-HC занимает втрое больше.
function Portable($exe, $key) {
    $d = Join-Path $box $key
    if (!(Test-Path $d)) {
        Copy-Item (Split-Path $exe) $d -Recurse
        $root = "HKCU:\Software\$key\$key"; $o = @('[Settings]')
        if (!$Clean) {
            foreach ($b in 'Settings', 'Internal Filters') {
                foreach ($q in @(Get-Item "$root\$b" -EA 0) + @(Get-ChildItem "$root\$b" -Recurse -EA 0) | ? { $_ }) {
                    if ($q.PSPath -notlike '*\Settings') { $o += "[$($q.Name -replace '^.*?\\Software\\[^\\]+\\[^\\]+\\')]" }
                    $o += $q.GetValueNames() | ? { $_ -and $q.GetValueKind($_) -in 'DWord', 'String' } | % { "$_=$($q.GetValue($_))" }
                }
            }
        }
        $o = @($o | ? { $_ -notmatch '^(Volume|Mute)=' }) -replace '^\[Settings\]$', "[Settings]`r`nVolume=0`r`nMute=1"
        [IO.File]::WriteAllText("$d\$([IO.Path]::GetFileNameWithoutExtension($exe)).ini", ($o -join "`r`n") + "`r`n", [Text.Encoding]::Unicode)
    }
    Join-Path $d (Split-Path $exe -Leaf)
}
# Имя, команда запуска, пауза, перемотка на n секунд от начала.
$known = [ordered]@{
    'blik'   = @{ exe = { $d = "$box\blik"; New-Item -ItemType Directory $d -Force | Out-Null; Copy-Item $Exe "$d\blik.exe"; [IO.File]::WriteAllText("$d\blik.ini", "volume=0`nmax=0`nlanguage=en`none_window=0`nresume=0`nnext=0`nkey_goto=120`n"); "$d\blik.exe" }; args = '"{0}"'; pause = { [void][Cp]::Win($id, 0x100, 0x20, 0, 0, 0) }; seek = { param($t) @(0x78) + @('{0}{1:00}' -f [int][Math]::Floor($t / 60), ($t % 60) | % ToCharArray | % { [int]$_ }) + 0x0D | % { [void][Cp]::Win($id, 0x100, $_, 0, 0, 0) } } }
    'mpc-hc' = @{ exe = { $e = Find 'mpc-hc64.exe'; if ($e) { Portable $e 'MPC-HC' } }; args = "`"{0}`" /new /play /slave $([Cp]::Host())"; pause = { [void][Cp]::Win($id, 0x111, 888, 0, 0, 0) }; seek = { param($t) [Cp]::Tell($id, 0xA0002000L, "$t") } }
    'mpc-be' = @{ exe = { $e = Find 'mpc-be64.exe'; if ($e) { Portable $e 'MPC-BE' } }; args = "`"{0}`" /new /play /slave $([Cp]::Host())"; pause = { [void][Cp]::Win($id, 0x111, 888, 0, 0, 0) }; seek = { param($t) [Cp]::Tell($id, 0xA0002000L, "$t") } }
    'vlc'    = @{ exe = { Find 'vlc.exe' }; args = "--ignore-config --gain=0 --no-one-instance --no-qt-privacy-ask --no-qt-recentplay --no-qt-error-dialogs --no-qt-updates-notif --extraintf rc --rc-quiet --rc-host 127.0.0.1:$port `"{0}`""; pause = { Rc 'pause' }; seek = { param($t) Rc "seek $t" } }
    'mpv'    = @{ exe = { Find 'mpv.exe' }; args = "--no-config --hwdec=auto-safe --keep-open=yes --volume=0 --input-ipc-server=\\.\pipe\blik-cmp-$PID `"{0}`""; pause = { Pipe '{"command":["set_property","pause",true]}' }; seek = { param($t) Pipe "{`"command`":[`"seek`",$t,`"absolute`"]}" } }
}
# Первая программа на новом рабочем столе получает лишние 2 МБ языковой панели: пусть это будет не плеер.
function Mid($v) { $v = @($v | sort); $v[[int][Math]::Floor($v.Count / 2)] }
. "$PSScriptRoot\quiet.ps1"
$anchor = [Cp]::Start("$env:WINDIR\System32\charmap.exe"); Start-Sleep 1
$music = $File -match '\.(mp3|flac|m4a|ogg|opus|wav|wma|aac)$'
$sum = [ordered]@{}
try {
    foreach ($run in 1..$Runs) {
        foreach ($n in $Players -split ',') {
            $k = $known[$n]; $e = & $k.exe
            if (!$e) { if ($run -eq 1) { "$n - not found, skipped" }; continue }
            $free = Free; $script:tcp = $null
            if (!$Anyway) { Wait-Quiet }
            $id = [Cp]::Start("`"$e`" " + ($k.args -f $File))
            # От запуска до первого кадра на экране; точность около 20 мс.
            $f = [Cp]::Watch($id, $(if ($music) { 1500 } else { 6000 }), $true, 0, 99999, $null)
            $opened = if ($f.Count) { $f[0].at } else { -1 }
            $marked = $f.Count -and $f[-1].frame -ge 0; $first = if ($marked) { $f[-1].at } else { -1 }
            $size = if ($music) { [Cp]::Win($id, 0, 0, 0, 0, 0) } else { [Cp]::Win($id, 0, 0, 0, 1280, 760) }
            Start-Sleep $Warm; $t = Tree $id; $c0 = Cpu $t; $w = [Diagnostics.Stopwatch]::StartNew(); Start-Sleep 3
            $cpu = ((Cpu $t) - $c0) / $w.Elapsed.TotalSeconds * 100; $g = Gpu $t; $a = Weigh $t; $took = $free - (Free)
            # Сколько разных кадров показано за две секунды.
            $shown = $null; $pic = ''
            if ($marked) {
                $f = @([Cp]::Burst($id, 2000, $(if ($Shots) { New-Item -ItemType Directory $Shots -Force | Out-Null; Join-Path (Resolve-Path $Shots) "$n.png" } else { $null })) | ? { $_.frame -ge 0 })
                $all = @($f.frame | sort -Unique)
                if ($all.Count -gt 1) { $shown = 100 * $all.Count / ($all[-1] - $all[0] + 1); $pic = "$($f[-1].w)x$($f[-1].h)" } else { $shown = 0 }
            }
            & $k.pause; Start-Sleep 2; $p = Weigh (Tree $id); $c0 = Cpu $t; Start-Sleep 2; $still = ((Cpu $t) - $c0) / 2 * 100
            # Снова играть и перематывать: всем одни и те же места.
            if ($n -like 'mpc*') { [void][Cp]::Win($id, 0x111, 887, 0, 0, 0) } elseif ($n -eq 'mpv') { Pipe '{"command":["set_property","pause",false]}' } else { & $k.pause }
            $hit = 0; $lags = @()
            foreach ($i in 1..$Seeks) {
                if (!$Anyway) { Stop-IfUsed }
                $to = $i * 17 % 50; $w = [Diagnostics.Stopwatch]::StartNew(); & $k.seek $to
                if ($marked) {
                    # Многие идут к ближайшему опорному кадру: полторы секунды в обе стороны годятся.
                    $f = [Cp]::Watch($id, 1500, $true, [Math]::Max(0, ($to - 1.5) * $Fps), ($to + 1.5) * $Fps, $null)
                    if ($f.Count -and $f[-1].frame -ge ($to - 1.5) * $Fps -and $f[-1].frame -le ($to + 1.5) * $Fps) { $hit++; $lags += $w.Elapsed.TotalMilliseconds }
                }
                elseif ($n -like 'mpc*' -and !$music) {
                    do { Start-Sleep -Milliseconds 30; $at = [Cp]::Place($id) } until ([Math]::Abs($at - $to) -le 1.5 -or $w.ElapsedMilliseconds -gt 1500)
                    if ([Math]::Abs($at - $to) -le 1.5) { $hit++; $lags += $w.Elapsed.TotalMilliseconds }
                }
                $rest = 450 - $w.ElapsedMilliseconds; if ($rest -gt 0) { Start-Sleep -Milliseconds $rest }
            }
            Start-Sleep 3; $s = Weigh (Tree $id); $alive = [bool](Get-Process -Id $id -EA 0)
            if ($script:tcp) { $script:tcp.Dispose() }
            Tree $id | % { Stop-Process -Id $_ -Force -EA 0 }; Start-Sleep -Milliseconds 700
            if (!$alive) { "$n - closed itself"; continue }
            if (!$sum[$n]) { $sum[$n] = @() }
            $sum[$n] += [pscustomobject]@{ ram = $a.ram; commit = $a.commit; vram = $g.mem; gpu = $g.load; took = $took; pause = $p.ram; seeks = $s.ram; cpu = $cpu; still = $still; opened = $opened; first = $first; shown = $shown; hit = $hit; lag = $(if ($lags) { Mid $lags } else { -1 }); marked = $marked; told = $marked -or $n -like 'mpc*' -and !$music; pic = $pic; size = $size; kids = $t.Count - 1 }
        }
    }
} finally {
    Stop-Process -Id $anchor -Force -EA 0
    Remove-Item $box -Recurse -Force -EA 0
}
"$(Split-Path $File -Leaf), $Runs run(s), MiB"
$row = '{0,-7}{1,7}{2,8}{3,9}{4,7}{5,8}{6,9}{7,7}{8,7}{9,9}{10,9}{11,9}{12,8}{13,8}{14,9}  {15}'
$row -f 'player', 'ram', 'commit', 'gpu mem', 'took', 'paused', 'after', 'cpu %', 'gpu %', 'paused %', 'open ms', 'frame ms', 'frames', 'seeks', 'seek ms', 'picture'
foreach ($n in $sum.Keys) {
    $v = $sum[$n]; $m = $v[0].marked; $no = '-'
    $row -f $n, ('{0:n1}' -f (Mid $v.ram)), ('{0:n1}' -f (Mid $v.commit)), ('{0:n0}' -f (Mid $v.vram)), ('{0:n0}' -f (Mid $v.took)), ('{0:n1}' -f (Mid $v.pause)), ('{0:n1}' -f (Mid $v.seeks)), ('{0:n1}' -f (Mid $v.cpu)), ('{0:n1}' -f (Mid $v.gpu)), ('{0:n1}' -f (Mid $v.still)), ('{0:n0}' -f (Mid $v.opened)), $(if ($m) { '{0:n0}' -f (Mid $v.first) } else { $no }), $(if ($m) { '{0:n0}%' -f (Mid $v.shown) } else { $no }), $(if ($v[0].told) { "$(Mid $v.hit)/$Seeks" } else { $no }), $(if ($v[0].told) { '{0:n0}' -f (Mid $v.lag) } else { $no }), "$($v[0].pic)$(if ($v[0].kids) { " +$($v[0].kids) child" })"
}
