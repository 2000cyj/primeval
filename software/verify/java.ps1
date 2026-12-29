# 校验 JDK 装没装 —— 顺带报版本。
#
# 用法：java.ps1 <安装目录> <可执行文件名>
# 输出：installed <版本号>（后端认 installed 这个词，后面跟的是版本号）
#       not-installed
#
# 只认 Eclipse Temurin（清单里那个供应商）：版本从卸载注册项的 DisplayVersion 拿，
# 正好跟 winget 上的版本号对得上（21.0.13.102 这种）。

param(
  [string]$Target = '',
  [string]$Exe = 'java'
)

function Get-TemurinVersions {
  $roots = @(
    'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall'
  )
  $found = @()
  foreach ($root in $roots) {
    foreach ($item in (Get-ChildItem -LiteralPath $root -ErrorAction SilentlyContinue)) {
      $props = Get-ItemProperty -LiteralPath $item.PSPath -ErrorAction SilentlyContinue
      if (-not $props) { continue }
      $name = [string]$props.DisplayName
      if ($name -notmatch 'Temurin|Adoptium') { continue }
      $version = [string]$props.DisplayVersion
      if ([string]::IsNullOrWhiteSpace($version)) { continue }
      $found += $version
    }
  }
  return $found
}

$versions = @(Get-TemurinVersions)
if ($versions.Count -gt 0) {
  # 挑最高的那个（同一台机器上装了好几版时，按最高的算“现在的”）。
  $top = $versions | Sort-Object { [version]($_ -replace '[^0-9.].*$', '') } -Descending | Select-Object -First 1
  Write-Output "installed $top"
  exit 0
}

# 兜底：PATH 上的 java。
$cmd = Get-Command -Name $Exe -CommandType Application -ErrorAction SilentlyContinue
if ($cmd) {
  Write-Output 'installed'
  exit 0
}

Write-Output 'not-installed'
exit 1
