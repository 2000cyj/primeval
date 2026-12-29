# 通用校验脚本 —— 判断一件软件装没装。
#
# 用法：check.ps1 <安装目录> <可执行文件名>
# 判定顺序：安装目录（目录本身 + 一级子目录）→ 全局 PATH。
# 输出：installed / not-installed（后端认这两个词）。
#
# 校验脚本是**通用**的：所有软件共用这一个，靠参数区分。

param(
  [string]$Target = '',
  [string]$Exe = ''
)

function Find-ExeInDir {
  param([string]$Dir, [string]$Name)
  if ([string]::IsNullOrWhiteSpace($Dir) -or -not (Test-Path -LiteralPath $Dir)) { return $false }
  $names = @("$Name.exe", "$Name.cmd", "$Name.bat", $Name)
  foreach ($n in $names) {
    if (Test-Path -LiteralPath (Join-Path $Dir $n)) { return $true }
  }
  foreach ($sub in (Get-ChildItem -LiteralPath $Dir -Directory -ErrorAction SilentlyContinue)) {
    foreach ($n in $names) {
      if (Test-Path -LiteralPath (Join-Path $sub.FullName $n)) { return $true }
    }
  }
  return $false
}

function Find-ExeOnPath {
  param([string]$Name)
  if ([string]::IsNullOrWhiteSpace($Name)) { return $false }
  foreach ($n in @($Name, "$Name.exe", "$Name.cmd", "$Name.bat")) {
    if (Get-Command -Name $n -CommandType Application -ErrorAction SilentlyContinue) { return $true }
  }
  return $false
}

if ([string]::IsNullOrWhiteSpace($Exe)) {
  Write-Output 'not-installed'
  exit 1
}

# 安装目录 + 系统常见安装位置（漏了它，手动装的软件会被误判成没装）。
$roots = @(
  $Target,
  $env:ProgramFiles,
  ${env:ProgramFiles(x86)},
  (Join-Path $env:LOCALAPPDATA 'Programs')
) | Where-Object { $_ -and (Test-Path -LiteralPath $_) }

$found = $false
foreach ($root in $roots) {
  if (Find-ExeInDir -Dir $root -Name $Exe) { $found = $true; break }
}

if ($found -or (Find-ExeOnPath -Name $Exe)) {
  Write-Output 'installed'
  exit 0
}

Write-Output 'not-installed'
exit 1
