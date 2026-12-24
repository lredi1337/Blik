<#
Собирает Blik для раздачи: папка dist, внутри архивы и их контрольные суммы.

  powershell -ExecutionPolicy Bypass -File tools\release.ps1
      Lite: один blik.exe, лицензия и описание. Играет то, что умеет сама Windows.
  powershell -ExecutionPolicy Bypass -File tools\release.ps1 -FFmpeg C:\ffmpeg\bin
      Ещё и Full: тот же blik.exe, а рядом ffmpeg.exe и ffprobe.exe из указанной папки.
      У FFmpeg своя лицензия (обычно GPL): её файл должен лежать в той же папке или на уровень выше.

Скрипт ничего не скачивает и не публикует.
#>
param([string]$FFmpeg = '', [string]$Out = "$PSScriptRoot\..\dist", [string]$Target = "$PSScriptRoot\..\target")
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..").Path
$ver = [regex]::Match([IO.File]::ReadAllText("$root\Cargo.toml"), '(?m)^version = "(.+?)"').Groups[1].Value
New-Item -ItemType Directory $Out, $Target -Force | Out-Null; $Out = (Resolve-Path $Out).Path; $Target = (Resolve-Path $Target).Path

# Папки этого компьютера не должны попасть внутрь файла.
$sep = [string][char]0x1f
$flags = @('-Ctarget-feature=+crt-static') + @(@("$env:USERPROFILE\.cargo", 'cargo'), @("$env:USERPROFILE\.rustup", 'rustup'), @($root, 'blik') | % { "--remap-path-prefix=$($_[0])=$($_[1])" })
$old = $env:CARGO_ENCODED_RUSTFLAGS
function Cargo { $ErrorActionPreference = 'Continue'; & cargo.exe @args --manifest-path "$root\Cargo.toml" --target-dir $Target; if ($LASTEXITCODE) { throw "cargo $($args[0]) failed" } }
Push-Location $root
try {
    Cargo test --release
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join $sep
    Cargo build --release
} finally { $env:CARGO_ENCODED_RUSTFLAGS = $old; Pop-Location }
$exe = "$Target\release\blik.exe"
if ([Text.Encoding]::GetEncoding(28591).GetString([IO.File]::ReadAllBytes($exe)).Contains($env:USERPROFILE)) { throw 'private path inside blik.exe' }

function Pack($name, $files) {
    $dir = Join-Path $Out $name; if (Test-Path $dir) { Remove-Item -Recurse -Force $dir }
    New-Item -ItemType Directory $dir | Out-Null; foreach ($f in $files.GetEnumerator()) { Copy-Item $f.Value (Join-Path $dir $f.Key) }
    Compress-Archive "$dir\*" "$dir.zip" -Force; Remove-Item -Recurse -Force $dir; "$dir.zip"
}
$files = [ordered]@{ 'blik.exe' = $exe; 'LICENSE.txt' = "$root\LICENSE"; 'THIRD-PARTY.md' = "$root\THIRD-PARTY.md"; 'README.md' = "$root\README.md"; 'README.ru.md' = "$root\README.ru.md"; 'CHANGELOG.md' = "$root\CHANGELOG.md" }
Copy-Item $exe "$Out\blik.exe" -Force
$made = @("$Out\blik.exe", (Pack "Blik-$ver-lite" $files))
if ($FFmpeg) {
    $lic = Get-ChildItem $FFmpeg, "$FFmpeg\.." -File | ? Name -match '^(LICENSE|COPYING)' | select -First 1
    if (!$lic) { throw "no FFmpeg license next to $FFmpeg" }
    # GPL требует сказать, что это за сборка и где её исходный код. Без ссылки на код архив не собираем.
    $note = Get-ChildItem $FFmpeg, "$FFmpeg\.." -File | ? Name -match '^README' | select -First 1
    $src = $(if ($note) { [regex]::Match([IO.File]::ReadAllText($note.FullName), '(?m)^Source Code:\s*(https://\S+)').Groups[1].Value })
    if (!$src) { throw "no source code link in the FFmpeg README next to $FFmpeg" }
    $about = @(& "$FFmpeg\ffmpeg.exe" -hide_banner -version) | select -First 3
    $info = "$Target\FFMPEG.txt"
    [IO.File]::WriteAllText($info, ((@('FFmpeg is a separate program by the FFmpeg developers, https://ffmpeg.org', 'It is not part of Blik and is not covered by the MIT license: see FFMPEG-LICENSE.txt.', 'Blik starts ffmpeg.exe and ffprobe.exe as they are. You may delete or replace them.', '', "Source code of this build: $src", '') + $about) -join "`r`n") + "`r`n")
    $files['FFMPEG.txt'] = $info
    $files['ffmpeg.exe'] = "$FFmpeg\ffmpeg.exe"; $files['ffprobe.exe'] = "$FFmpeg\ffprobe.exe"; $files['FFMPEG-LICENSE.txt'] = $lic.FullName
    $made += Pack "Blik-$ver-full" $files
}
# С переводом строки LF: иначе sha256sum -c ищет файлы с лишним знаком в имени.
$sums = $made | % { '{0}  {1}' -f (Get-FileHash $_ -Algorithm SHA256).Hash.ToLower(), (Split-Path $_ -Leaf) }
[IO.File]::WriteAllText("$Out\SHA256SUMS.txt", ($sums -join "`n") + "`n")
$made | % { '{0,10:n0} KB  {1}' -f ((Get-Item $_).Length / 1KB), (Split-Path $_ -Leaf) }
