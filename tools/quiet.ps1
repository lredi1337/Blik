<#
Проверки не должны мешать человеку за компьютером. Подключается так: . "$PSScriptRoot\quiet.ps1"
  In-Use       занят ли компьютер: открыт плеер, что-то звучит или программа на весь экран
  Wait-Quiet   ждёт, пока освободится; не дождалась: ошибка
  Stop-IfUsed  останавливает проверку, если человек вернулся (смотрит не чаще раза в 2 секунды)
Плееры самих проверок стоят на скрытом рабочем столе и беззвучны, поэтому не в счёт.
#>
Add-Type @"
using System;using System.Runtime.InteropServices;
public class Quiet{
[ComImport,Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]class En{}
[ComImport,Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"),InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]interface IEn{int No();[PreserveSig]int Get(int flow,int role,out IDev d);}
[ComImport,Guid("D666063F-1587-4E43-81F1-B948E807363F"),InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]interface IDev{[PreserveSig]int Activate(ref Guid i,int c,IntPtr p,[MarshalAs(UnmanagedType.IUnknown)]out object o);}
[ComImport,Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064"),InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]interface IMeter{[PreserveSig]int Peak(out float v);}
[DllImport("shell32.dll")]static extern int SHQueryUserNotificationState(out int s);
public static bool Full(){int s;return SHQueryUserNotificationState(out s)==0&&(s==2||s==3||s==4);}
public static bool Loud(){try{IDev d;if(((IEn)(object)new En()).Get(0,1,out d)!=0)return false;var g=new Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064");object o;if(d.Activate(ref g,23,IntPtr.Zero,out o)!=0)return false;
for(int i=0;i<5;i++){float v;if(((IMeter)o).Peak(out v)==0&&v>0.0005f)return true;System.Threading.Thread.Sleep(20);}}catch{}return false;}
}
"@
function In-Use {
    # У окон на скрытом рабочем столе MainWindowHandle отсюда не виден.
    $p = Get-Process blik, vlc, mpc-hc, mpc-hc64, mpc-be, mpc-be64, mpv -EA 0 | ? { $_.MainWindowHandle -ne 0 } | select -First 1
    if ($p) { return "$($p.ProcessName) is open" }
    if ([Quiet]::Full()) { return 'a full screen program is running' }
    if ([Quiet]::Loud()) { return 'sound is playing' }
}
function Wait-Quiet($min = 10) {
    $t = [Diagnostics.Stopwatch]::StartNew(); $told = $false
    while ($why = In-Use) {
        if (!$told) { Write-Host "waiting: $why"; $told = $true }
        if ($t.Elapsed.TotalMinutes -ge $min) { throw "not started: $why" }
        Start-Sleep 5
    }
}
$script:looked = [Diagnostics.Stopwatch]::StartNew()
function Stop-IfUsed {
    if ($script:looked.ElapsedMilliseconds -lt 2000) { return }
    $script:looked.Restart(); $why = In-Use
    if ($why) { throw "stopped so as not to get in the way: $why" }
}
