# 校验 Python 装没装 —— 顺带报版本。
#
# 用法：python.ps1 <安装目录> <可执行文件名>
# 输出：installed <版本号>（后端认 installed 这个词，后面跟的是版本号）
#       not-installed
#
# winget 装的 Python 在 %LOCALAPPDATA%\Programs\Python\Python3xx\，比通用脚本查的深一层，
# 所以单独写一个。

param(
  [string]$Target = '',
  [string]$Exe = 'python'
)

$roots = @(
  (Join-Path $env:LOCALAPPDATA 'Programs\Python'),
  (Join-Path $env:ProgramFiles 'Python'),
  (Join-Path ${env:ProgramFiles(x86)} 'Python')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }

foreach ($root in $roots) {
  foreach ($dir in (Get-ChildItem -LiteralPath $root -Directory -ErrorAction SilentlyContinue)) {
    $exePath = Join-Path $dir.FullName 'python.exe'
    if (-not (Test-Path -LiteralPath $exePath)) { continue }
    $out = (& $exePath --version 2>&1 | Out-String).Trim()
    if ($out -match '([0-9]+\.[0-9]+\.[0-9]+)') {
      Write-Output "installed $($Matches[1])"
    } else {
      Write-Output 'installed'
    }
    exit 0
  }
}

# 兜底：PATH 上的 python。
$cmd = Get-Command -Name $Exe -CommandType Application -ErrorAction SilentlyContinue
if ($cmd) {
  $out = (& $cmd.Source --version 2>&1 | Out-String)
  if ($out -match '([0-9]+\.[0-9]+\.[0-9]+)') {
    Write-Output "installed $($Matches[1])"
  } else {
    Write-Output 'installed'
  }
  exit 0
}

Write-Output 'not-installed'
exit 1
