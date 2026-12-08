# Runs site/public/install.ps1 end to end on Windows against a release served from this computer.
# The twin of scripts/test-install.sh.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\test-install.ps1 -Program target\debug\zerohead.exe
#
# The installs and uninstalls run in Windows PowerShell 5.1 (powershell.exe, on every Windows);
# -Shell pwsh.exe runs them in PowerShell 7 instead.
#
# It packs the program it is given as a release (and again under a later version), serves both
# from a stand-in download server on localhost, and checks: the file itself (ASCII, no BOM, one
# block that ends the file), every prefix of it (a download cut short runs nothing), a processor
# that is not x64, an empty bucket, a wrong SHA-256 (also over an existing install), the install
# through `irm | iex`, the PATH entry, an update while the program runs (renamed to
# .zerohead.previous.exe), and `-Uninstall` through `& ([scriptblock]::Create((irm ...)))`, which
# keeps the data and names it. With the real program it also checks the service: the scheduled
# task \zerohead\zerohead-test-<pid>, its server answering on its port, restarted by the update and
# by `zerohead restart`, and gone after the uninstall. -NoService is for a stand-in program that
# makes no scheduled task: those checks are skipped, and the test starts the program itself so
# that it is running during the update.
#
# It never touches your own install: LOCALAPPDATA, TEMP, TMP and ZEROHEAD_HOME point into a
# temporary folder (so the program goes to <temporary folder>\localappdata\Programs\zerohead), whose
# name has a space and a letter outside ASCII in it, as a user's folder may. The server gets a free
# port (never 4747), and the service is the scheduled task \zerohead\zerohead-test-<pid>, made in
# runtime mode (ZEROHEAD_SERVICE_RUNTIME=1: no log-on trigger, so a test stopped before its
# clean-up leaves no task that starts at your next log-on). It changes your user's PATH (HKCU\Environment) only by adding and
# removing that temporary folder, and checks at the end that the PATH and the other values there
# are exactly as they were. Whatever happens, the task, the processes it started (by PID) and the
# temporary folder are removed at the end, and the end checks that they are.
param(
  [Parameter(Mandatory = $true)][string]$Program,
  [switch]$NoService,
  [string]$Shell = 'powershell.exe'
)
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

$repo = Split-Path -Parent $PSScriptRoot
$script = Join-Path $repo 'site\public\install.ps1'
$Program = (Resolve-Path -LiteralPath $Program).Path
# "zerohead installtest Zoe-<pid>", the e with a diaeresis (written as a code, as this file is ASCII).
$tmp = Join-Path ([IO.Path]::GetTempPath()) ("zerohead installtest Zo" + [char]0x00EB + "-$PID")
$name = "zerohead-test-$PID"
$failures = 0
$started = New-Object System.Collections.Generic.List[int]

function Pass([string]$Text) { Write-Host "PASS $Text" }
function Failed([string]$Text) { Write-Host "FAIL $Text"; $script:failures++ }
function Check([string]$Text, [bool]$Ok) { if ($Ok) { Pass $Text } else { Failed $Text } }
function Has([string]$Words, [string]$Out) { return $Out.Contains($Words) }
# What the program prints, read as the UTF-8 it writes (PowerShell would read the console's code
# page, and the folders here are named outside ASCII).
function Read-Program([string]$Program, [string[]]$Arguments) {
  $saved = [Console]::OutputEncoding
  [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false
  try { return (& $Program @Arguments 2>&1 | Out-String) } finally { [Console]::OutputEncoding = $saved }
}
function Show([string]$Out) { foreach ($line in ($Out -split "`r?`n")) { Write-Host "  | $line" } }

# The user's PATH as it is stored, and the names of every value beside it.
function Get-EnvironmentState {
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
  try {
    $names = @($key.GetValueNames() | Sort-Object)
    $raw = $null
    $kind = $null
    if ($names -contains 'Path') {
      $raw = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
      $kind = [string]$key.GetValueKind('Path')
    }
    return [pscustomobject]@{ Names = ($names -join '|'); Path = $raw; Kind = $kind }
  } finally {
    $key.Close()
  }
}
function Get-UserPathEntries { return @(([string](Get-EnvironmentState).Path) -split ';') }

function Free-Port {
  do {
    $listener = New-Object Net.Sockets.TcpListener ([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    $port = $listener.LocalEndpoint.Port
    $listener.Stop()
  } while ($port -eq 4747)
  return $port
}

function Get-Task { Get-ScheduledTask -TaskPath '\zerohead\' -TaskName $name -ErrorAction SilentlyContinue }
function Get-OurProcesses { @(Get-Process | Where-Object { try { $_.Path -and $_.Path.StartsWith($tmp, [StringComparison]::OrdinalIgnoreCase) } catch { $false } }) }
function Get-ListenerPid([int]$Port) {
  $c = Get-NetTCPConnection -LocalPort $Port -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1
  if ($c) { return [int]$c.OwningProcess } else { return 0 }
}
function Test-Health([int]$Port) {
  try { Invoke-WebRequest -UseBasicParsing -TimeoutSec 5 "http://127.0.0.1:$Port/api/health" | Out-Null; return $true } catch { return $false }
}

# Sets one variable of this process, or removes it for $null. (Never through
# [Environment]::SetEnvironmentVariable with $null: PowerShell passes $null to it as '', which can
# leave an empty variable, and an empty PROCESSOR_ARCHITEW6432 empties PROCESSOR_ARCHITECTURE in
# every 64-bit program started after it.)
function Set-ProcessVariable([string]$Name, $Value) {
  if ($null -eq $Value) { Remove-Item -LiteralPath "Env:$Name" -ErrorAction SilentlyContinue }
  else { Set-Item -LiteralPath "Env:$Name" -Value $Value }
}
# Runs $Shell (Windows PowerShell 5.1 unless -Shell says otherwise) with this test's environment,
# and returns what it printed (every stream) and its exit code.
function Invoke-Shell([string]$Command, [hashtable]$Env = @{}) {
  $saved = @{}
  foreach ($k in $Env.Keys) { $saved[$k] = [Environment]::GetEnvironmentVariable($k, 'Process'); Set-ProcessVariable $k $Env[$k] }
  try {
    $ErrorActionPreference = 'Continue'
    $out = & $Shell -NoProfile -ExecutionPolicy Bypass -Command $Command 2>&1 | Out-String
    return [pscustomobject]@{ Out = $out; Code = $LASTEXITCODE }
  } finally {
    foreach ($k in $saved.Keys) { Set-ProcessVariable $k $saved[$k] }
  }
}
# The documented commands, against the stand-in server: `irm | iex` to install, the scriptblock
# form to uninstall. $LASTEXITCODE is what the installer sets.
function Install-From([string]$Bucket, [hashtable]$Env = @{}) {
  $Env['ZEROHEAD_DOWNLOAD_URL'] = "$url/$Bucket"
  return Invoke-Shell "irm $url/install.ps1 | iex; exit `$LASTEXITCODE" $Env
}
function Uninstall([hashtable]$Env = @{}) {
  return Invoke-Shell "& ([scriptblock]::Create((irm $url/install.ps1))) -Uninstall; exit `$LASTEXITCODE" $Env
}

# pack <program> <version> <folder>: a release laid out as the bucket holds it, the entries named
# with forward slashes as the release's tar.exe writes them.
function Pack([string]$From, [string]$Version, [string]$Folder) {
  $folderName = "zerohead-$Version-windows-x86_64"
  $releases = Join-Path $Folder "releases\$Version"
  New-Item -ItemType Directory -Force -Path $releases, (Join-Path $Folder 'latest') | Out-Null
  $zipPath = Join-Path $releases "$folderName.zip"
  $zip = [IO.Compression.ZipFile]::Open($zipPath, 'Create')
  try {
    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $From, "$folderName/zerohead.exe")
    [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, (Join-Path $repo 'LICENSE'), "$folderName/LICENSE")
  } finally {
    $zip.Dispose()
  }
  $sum = (Get-FileHash -Algorithm SHA256 -LiteralPath $zipPath).Hash.ToLowerInvariant()
  [IO.File]::WriteAllText("$zipPath.sha256", "$sum  $folderName.zip`n")
  [IO.File]::WriteAllText((Join-Path $Folder 'latest\windows-x86_64'), "version=$Version`nfile=$folderName.zip`nsha256=$sum`n")
}

$before = Get-EnvironmentState
$hadTaskFolder = $false
try {
  $scheduler = New-Object -ComObject Schedule.Service
  $scheduler.Connect()
  try { [void]$scheduler.GetFolder('\zerohead'); $hadTaskFolder = $true } catch { }
} catch { }

function Cleanup {
  $exe = Join-Path $script:installDir 'zerohead.exe'
  if (Test-Path -LiteralPath $exe) { & $exe service uninstall *> $null }
  if (Get-Task) { Unregister-ScheduledTask -TaskPath '\zerohead\' -TaskName $name -Confirm:$false -ErrorAction SilentlyContinue }
  foreach ($p in $script:started) { Stop-Process -Id $p -Force -ErrorAction SilentlyContinue }
  foreach ($p in (Get-OurProcesses)) { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue }
  # Only this test's entries leave the PATH; nothing else in it is written back.
  $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
  try {
    if ($key.GetValueNames() -contains 'Path') {
      $raw = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
      $kept = @($raw -split ';' | Where-Object { -not $_.StartsWith($tmp, [StringComparison]::OrdinalIgnoreCase) }) -join ';'
      if ($kept -ne $raw) { $key.SetValue('Path', $kept, $key.GetValueKind('Path')) }
    }
    if ($key.GetValueNames() -contains 'ZEROHEAD_INSTALL_NOTICE') { $key.DeleteValue('ZEROHEAD_INSTALL_NOTICE') }
  } finally {
    $key.Close()
  }
  if (-not $script:hadTaskFolder) {
    try {
      $s = New-Object -ComObject Schedule.Service
      $s.Connect()
      $f = $s.GetFolder('\zerohead')
      if ($f.GetTasks(1).Count -eq 0 -and $f.GetFolders(0).Count -eq 0) { $s.GetFolder('\').DeleteFolder('zerohead', 0) }
    } catch { }
  }
  Start-Sleep -Milliseconds 500
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}

# The temporary home comes first: everything below acts inside it.
New-Item -ItemType Directory -Path $tmp, "$tmp\tmpdir", "$tmp\localappdata" | Out-Null
$env:LOCALAPPDATA = "$tmp\localappdata"
$env:TEMP = "$tmp\tmpdir"
$env:TMP = "$tmp\tmpdir"
$env:ZEROHEAD_SERVICE_NAME = $name
$env:ZEROHEAD_SERVICE_RUNTIME = '1'
foreach ($v in 'ZEROHEAD_HOME', 'ZEROHEAD_PORT', 'ZEROHEAD_INSTALL_DIR', 'ZEROHEAD_BIND', 'ZEROHEAD_WEB_DIR', 'ZEROHEAD_DOWNLOAD_URL') {
  Remove-Item -LiteralPath "Env:$v" -ErrorAction SilentlyContinue
}
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\zerohead'
$exe = Join-Path $installDir 'zerohead.exe'
if (-not $installDir.StartsWith("$tmp\", [StringComparison]::OrdinalIgnoreCase)) { throw "the install folder $installDir is not inside $tmp" }

try {
  $version = ((& $Program --version) -split ' ')[1]
  $next = "$version.1"
  Write-Host "program: $Program; service: $(-not $NoService); shell: $Shell; task \zerohead\$name; releases $version and $next"

  # 0. The file itself.
  $bytes = [IO.File]::ReadAllBytes($script)
  Check 'install.ps1 is ASCII, with no byte-order mark' (-not ($bytes | Where-Object { $_ -gt 127 }))
  $text = [Text.Encoding]::ASCII.GetString($bytes)
  Check 'install.ps1 ends with its closing brace and a line break' ($text.TrimEnd("`r", "`n").EndsWith('}') -and $text.EndsWith("`n"))
  # PowerShell 7.0 has no Tls13, and Windows 10 cannot make a TLS 1.3 connection: TLS 1.2 is asked
  # for everywhere.
  Check 'install.ps1 asks for TLS 1.2, never for Tls13' (-not $text.Contains('Tls13'))

  # The downloads: a release (good), the same program under a later version (next), one with a
  # damaged archive (bad), and an empty bucket. install.ps1 itself is served too, for `irm`.
  $served = "$tmp\served"
  New-Item -ItemType Directory -Force -Path "$served\empty" | Out-Null
  Pack $Program $version "$served\good"
  Pack $Program $next "$served\next"
  Copy-Item -Recurse "$served\good" "$served\bad"
  $badZip = "$served\bad\releases\$version\zerohead-$version-windows-x86_64.zip"
  [IO.File]::AppendAllText($badZip, 'x')
  Copy-Item -LiteralPath $script -Destination "$served\install.ps1"

  # The stand-in server: files from $served on localhost, as plain bytes (as the website sends a
  # file it has no type for).
  $dport = Free-Port
  $serve = "$tmp\serve.ps1"
  Set-Content -LiteralPath $serve -Encoding ASCII -Value @'
param([int]$Port, [string]$Root)
$listener = New-Object Net.HttpListener
$listener.Prefixes.Add("http://localhost:$Port/")
$listener.Start()
while ($true) {
  $c = $listener.GetContext()
  $rel = [Uri]::UnescapeDataString($c.Request.Url.AbsolutePath.TrimStart('/'))
  $path = Join-Path $Root ($rel -replace '/', '\')
  if ($rel -notmatch '\.\.' -and (Test-Path -LiteralPath $path -PathType Leaf)) {
    $body = [IO.File]::ReadAllBytes($path)
    $c.Response.ContentType = 'application/octet-stream'
    $c.Response.ContentLength64 = $body.Length
    $c.Response.OutputStream.Write($body, 0, $body.Length)
  } else {
    $c.Response.StatusCode = 404
  }
  $c.Response.Close()
}
'@
  $server = Start-Process powershell.exe -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$serve`"", $dport, "`"$served`"" -WindowStyle Hidden -PassThru
  $started.Add($server.Id)
  $url = "http://localhost:$dport"
  foreach ($i in 1..100) {
    try { Invoke-WebRequest -UseBasicParsing "$url/good/latest/windows-x86_64" | Out-Null; break } catch { Start-Sleep -Milliseconds 100 }
  }

  function Nothing-Installed { return (-not (Test-Path -LiteralPath "$tmp\localappdata\Programs")) -and (-not (Get-ChildItem -Force "$tmp\tmpdir")) -and (-not (Get-Task)) }
  function Refused([string]$Case, [string]$Words, $Result) {
    Check "${Case}: refused" ($Result.Code -ne 0)
    Check "${Case}: says so" (Has $Words $Result.Out)
    if (-not (Has $Words $Result.Out)) { Show $Result.Out }
    Check "${Case}: nothing installed, nothing left behind" (Nothing-Installed)
  }

  # 1. A processor that is not x64 changes nothing.
  $r = Install-From 'good' @{ PROCESSOR_ARCHITECTURE = 'ARM64'; PROCESSOR_ARCHITEW6432 = $null }
  Refused 'ARM64' 'runs on 64-bit x86 Windows (x64), and this Windows is ARM64' $r
  # With neither variable set, the processor is read from the system: on x64 it goes on to download.
  $r = Install-From 'empty' @{ PROCESSOR_ARCHITECTURE = $null; PROCESSOR_ARCHITEW6432 = $null }
  Refused 'no processor variables' 'Could not download' $r

  # 2. Downloads that fail: an empty bucket, a wrong SHA-256.
  Refused 'empty bucket' 'Could not download' (Install-From 'empty')
  Refused 'wrong checksum' 'SHA-256 does not match' (Install-From 'bad')

  # 3. A wrong SHA-256 over an existing install leaves it exactly as it was.
  New-Item -ItemType Directory -Force -Path $installDir | Out-Null
  [IO.File]::WriteAllText($exe, 'old zerohead')
  $r = Install-From 'bad'
  Check 'mismatch over an install: refused' ($r.Code -ne 0)
  Check 'mismatch over an install: the old program is untouched' ([IO.File]::ReadAllText($exe) -eq 'old zerohead')
  Check 'mismatch over an install: no .zerohead.new.exe' (-not (Test-Path -LiteralPath "$installDir\.zerohead.new.exe"))
  Check 'mismatch over an install: no temporary folder' (-not (Get-ChildItem -Force "$tmp\tmpdir"))
  Remove-Item -Recurse -Force "$tmp\localappdata\Programs"

  # 4. A download cut short anywhere runs nothing: every prefix of the script either does not parse
  # or, run, does nothing (prints nothing and downloads nothing; the address here answers nothing).
  # (Up to the closing brace, which is the last character but the line break: \n here, \r\n in a
  # checkout that turned line ends into Windows ones.)
  $ran = @()
  $brace = $text.TrimEnd("`r", "`n").Length - 1
  $env:ZEROHEAD_DOWNLOAD_URL = 'http://localhost:1'
  for ($n = 0; $n -le $brace; $n++) {
    try { $block = [scriptblock]::Create($text.Substring(0, $n)) } catch { continue }
    $out = & $block *>&1 | Out-String
    if ($out.Trim() -or (Test-Path -LiteralPath "$tmp\localappdata\Programs")) { $ran += $n }
  }
  Remove-Item -LiteralPath Env:ZEROHEAD_DOWNLOAD_URL
  Check "every prefix of the script that lacks its closing brace ($($brace + 1) of them) runs nothing" ($ran.Count -eq 0)
  if ($ran.Count) { Write-Host "  ran at: $($ran -join ' ')" }
  Check 'the prefix test left nothing' (Nothing-Installed)

  # 5. The install, through `irm | iex`, with its own port and data folder.
  $port = Free-Port
  $data = "$tmp\my-data"
  $settings = @{ ZEROHEAD_PORT = "$port"; ZEROHEAD_HOME = $data }
  $r = Install-From 'good' $settings
  Show $r.Out
  Check 'install: succeeds' ($r.Code -eq 0)
  Check 'install: the program is in %LOCALAPPDATA%\Programs\zerohead' (Test-Path -LiteralPath $exe)
  Check 'install: the program runs' ((& $exe --version) -eq "zerohead $version")
  Check 'install: says so' (Has "Installed zerohead $version as $exe." $r.Out)
  Check 'install: the folder is on the user PATH' ((Get-UserPathEntries) -contains $installDir)
  Check 'install: the PATH keeps its kind' ((Get-EnvironmentState).Kind -eq $before.Kind -or $null -eq $before.Kind)
  Check 'install: says the PATH changed' (Has "Added $installDir to your PATH" $r.Out)
  Check 'install: no temporary folder left' (-not (Get-ChildItem -Force "$tmp\tmpdir"))
  if ($NoService) {
    Write-Host 'SKIP the service (-NoService: a stand-in program)'
    $running = Start-Process -FilePath $exe -ArgumentList 'serve' -WindowStyle Hidden -PassThru
    $started.Add($running.Id)
  } else {
    Check 'install: the scheduled task \zerohead\<name> exists' ($null -ne (Get-Task))
    Check 'install: prints the address' (Has "Address: http://localhost:$port" $r.Out)
    Check 'install: prints the pairing link' (Has "Open http://localhost:$port/pair#code=" $r.Out)
    Check 'install: the server answers on its port' (Test-Health $port)
    Check 'install: the data folder is the one given' (Test-Path -LiteralPath "$data\instance.sqlite")
    $status = Read-Program $exe @('service', 'status')
    Check 'status: reads back the port and data folder' ((Has "Address: http://127.0.0.1:$port" $status) -and (Has "Data folder: $data" $status))
  }

  # 6. An update to the next release while the program runs, giving no settings.
  $pidBefore = if ($NoService) { $running.Id } else { Get-ListenerPid $port }
  $r = Install-From 'next'
  Show $r.Out
  Check 'update: succeeds' ($r.Code -eq 0)
  Check 'update: installed the next release' (Has "Installed zerohead $next" $r.Out)
  Check 'update: the running program was renamed to .zerohead.previous.exe' (Test-Path -LiteralPath "$installDir\.zerohead.previous.exe")
  Check 'update: the PATH has the folder once' (@((Get-UserPathEntries) | Where-Object { $_ -eq $installDir }).Count -eq 1)
  if ($NoService) {
    Check 'update: the old program kept running' ($null -ne (Get-Process -Id $running.Id -ErrorAction SilentlyContinue))
    Stop-Process -Id $running.Id -Force
  } else {
    Check 'update: says it keeps the data folder and port' (Has "Keeping what the installed service has: data folder $data, port $port." $r.Out)
    foreach ($i in 1..100) { if (Test-Health $port) { break }; Start-Sleep -Milliseconds 100 }
    $pidAfter = Get-ListenerPid $port
    Check 'update: restarted the service' ($pidAfter -ne 0 -and $pidAfter -ne $pidBefore)
    Check 'update: the server answers on its port' (Test-Health $port)
    # 7. `zerohead restart` restarts this test task (ZEROHEAD_SERVICE_NAME names it).
    $out = Read-Program $exe @('restart')
    Check 'restart: succeeds' ($LASTEXITCODE -eq 0)
    Check 'restart: says so' (Has "Restarted $name." $out)
    foreach ($i in 1..100) { if (Test-Health $port) { break }; Start-Sleep -Milliseconds 100 }
    Check 'restart: a new process' ((Get-ListenerPid $port) -notin 0, $pidAfter)
  }

  # 8. Uninstall, through the scriptblock form: keeps the data and names it. It also removes what an
  # update leaves beside the program. The program is held open for 3 seconds after the uninstall
  # starts, as a service that is still stopping holds it, and the uninstall waits for it. The real
  # program is not told the data folder: `service uninstall` reads it back from the task.
  foreach ($leftover in '.zerohead.copy', '.zerohead.new.exe', '.zerohead.download') {
    [IO.File]::WriteAllText((Join-Path $installDir $leftover), 'leftover')
  }
  $held = "$tmp\held"
  $holder = Start-Process $Shell -ArgumentList '-NoProfile', '-Command', "`$f = [IO.File]::Open('$exe', 'Open', 'Read', 'Read'); [IO.File]::WriteAllText('$held', ''); Start-Sleep -Seconds 3; `$f.Close()" -WindowStyle Hidden -PassThru
  $started.Add($holder.Id)
  foreach ($i in 1..100) { if (Test-Path -LiteralPath $held) { break }; Start-Sleep -Milliseconds 100 }
  Check 'uninstall: the program is held open when it starts' (Test-Path -LiteralPath $held)
  $r = if ($NoService) { Uninstall @{ ZEROHEAD_HOME = $data } } else { Uninstall }
  Show $r.Out
  Check 'uninstall: succeeds' ($r.Code -eq 0)
  Check 'uninstall: the program is gone' (-not (Test-Path -LiteralPath $exe))
  Check 'uninstall: .zerohead.previous.exe is gone' (-not (Test-Path -LiteralPath "$installDir\.zerohead.previous.exe"))
  foreach ($leftover in '.zerohead.copy', '.zerohead.new.exe', '.zerohead.download') {
    Check "uninstall: $leftover is gone" (-not (Test-Path -LiteralPath (Join-Path $installDir $leftover)))
  }
  Check 'uninstall: the install folder is gone' (-not (Test-Path -LiteralPath $installDir))
  Check 'uninstall: the folder is gone from the PATH' (-not ((Get-UserPathEntries) -contains $installDir))
  Check 'uninstall: says the data is kept' (Has 'Your data is kept in' $r.Out)
  # The program writes UTF-8, and the folder's name is not ASCII: it must come out as it is.
  Check 'uninstall: names the data folder (the one the service used)' (Has "Your data is kept in $data." $r.Out)
  if (-not $NoService) {
    Check 'uninstall: the data is kept' (Test-Path -LiteralPath "$data\instance.sqlite")
    Check 'uninstall: the scheduled task is gone' ($null -eq (Get-Task))
    Check 'uninstall: the server stopped' (-not (Test-Health $port))
  }
  $r = Invoke-Shell "& ([scriptblock]::Create((irm $url/install.ps1))) -Uninstal; exit `$LASTEXITCODE"
  Check 'an unknown option: refused, and says so' (($r.Code -ne 0) -and (Has 'Unknown option: -Uninstal. The only option is -Uninstall.' $r.Out))
  $r = Uninstall
  Check 'uninstall again: says there is nothing to remove' (($r.Code -eq 0) -and (Has 'so there is nothing to remove' $r.Out))
  # A task left with the program gone: refused, the whole message given at once, the task kept.
  $action = New-ScheduledTaskAction -Execute 'cmd.exe' -Argument '/c exit 0'
  Register-ScheduledTask -TaskPath '\zerohead\' -TaskName $name -Action $action | Out-Null
  $r = Uninstall
  Check 'leftover task: refused' ($r.Code -ne 0)
  Check 'leftover task: says how to remove it, and that the data is kept' ((Has "Unregister-ScheduledTask -TaskPath '\zerohead\' -TaskName '$name'" $r.Out) -and (Has 'Your data folder is left as it is.' $r.Out))
  Check 'leftover task: the task is kept' ($null -ne (Get-Task))
  Unregister-ScheduledTask -TaskPath '\zerohead\' -TaskName $name -Confirm:$false
} catch {
  Failed "the test stopped: $($_.Exception.Message) (line $($_.InvocationInfo.ScriptLineNumber))"
}

# Nothing of the test is left: clean up now and look.
Cleanup
$after = Get-EnvironmentState
Check 'clean: the user PATH is exactly as it was' (($after.Path -ceq $before.Path) -and ($after.Kind -eq $before.Kind))
Check 'clean: HKCU\Environment has the same values as before' ($after.Names -eq $before.Names)
Check 'clean: no scheduled task' ($null -eq (Get-Task))
Check 'clean: no process from the test' (@(Get-OurProcesses).Count -eq 0)
Check 'clean: no temporary folder' (-not (Test-Path -LiteralPath $tmp))

if ($failures -ne 0) {
  Write-Host "$failures check(s) failed."
  exit 1
}
Write-Host 'All install checks passed.'
