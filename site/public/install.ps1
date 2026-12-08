# Installs zerohead for your user on Windows x64, in Windows PowerShell 5.1 or PowerShell 7:
#
#   irm https://zerohead.app/install.ps1 | iex
#
# What it does, from top to bottom:
#   1. Checks that this is 64-bit x86 Windows, and changes nothing if it is not.
#   2. Reads which release is the latest from the download address below (over TLS 1.2).
#   3. Downloads that release and checks its SHA-256. On a mismatch it stops and installs nothing.
#   4. Unpacks it in a temporary folder and puts zerohead.exe in %LOCALAPPDATA%\Programs\zerohead
#      (or $env:ZEROHEAD_INSTALL_DIR), after checking that it runs there. A zerohead.exe that is
#      running is renamed to .zerohead.previous.exe first, as Windows cannot replace a running
#      program. Then it adds that folder to your user's PATH (HKCU, no administrator rights).
#   5. Runs `zerohead service install`, which starts zerohead in the background at log-on as a
#      scheduled task of your own and prints its address and a link to pair your browser.
#
# It needs no administrator rights, and sends nothing anywhere except the download requests. Run
# it again to update to the latest release; the service restarts with it and keeps its data folder
# and port. zerohead.exe is not signed with a code-signing certificate yet.
#
# To remove the program, the service and the PATH entry (your data is kept):
#
#   & ([scriptblock]::Create((irm https://zerohead.app/install.ps1))) -Uninstall
#
# When something fails it says why, sets $LASTEXITCODE to 1 and leaves your PowerShell window open
# (it never calls exit). The whole script is one block, and its closing brace is its last
# character: PowerShell reads a script to the end before it runs any of it, so a download cut
# short anywhere runs nothing. (So it has no param() line; -Uninstall is read from the arguments
# the script was given.)
& {
  # Everything here stays in this block: the settings below and the variables end with it.
  Set-StrictMode -Version 2.0
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  # The arguments the script was given; none through `irm | iex`.
  $given = @(@(Get-Variable -Name args -Scope 1 -ValueOnly -ErrorAction SilentlyContinue) | Where-Object { "$_" -ne '' })
  $DownloadUrl = 'https://zerohead.app/download'
  if ($env:ZEROHEAD_DOWNLOAD_URL) { $DownloadUrl = $env:ZEROHEAD_DOWNLOAD_URL.TrimEnd('/') }
  $Platform = 'windows-x86_64'
  $ServiceName = 'zerohead'
  if ($env:ZEROHEAD_SERVICE_NAME) { $ServiceName = $env:ZEROHEAD_SERVICE_NAME }

  function Say([string]$Text) { Write-Host $Text }

  # Runs a program with its output shown (or hidden with -Quiet) and returns its exit code. A
  # program that cannot start at all is exit code 1. zerohead writes UTF-8, which PowerShell reads
  # in the console's code page unless told, so a folder named outside ASCII would come out wrong:
  # its output is read as UTF-8 and shown once the console's code page is back.
  function Invoke-Program([string]$Program, [string[]]$Arguments, [switch]$Quiet) {
    $ErrorActionPreference = 'Continue'
    if ($Quiet) {
      try { & $Program @Arguments *> $null; return $LASTEXITCODE } catch { return 1 }
    }
    $saved = [Console]::OutputEncoding
    try { [Console]::OutputEncoding = New-Object Text.UTF8Encoding $false } catch { }
    try {
      $out = & $Program @Arguments
      $code = $LASTEXITCODE
    } catch {
      $out = $null
      $code = 1
    } finally {
      try { [Console]::OutputEncoding = $saved } catch { }
    }
    $out | Out-Host
    return $code
  }

  # Downloads $Url to $OutFile, over TLS 1.2: PowerShell 7.0 has no TLS 1.3 setting and Windows 10
  # cannot make a TLS 1.3 connection.
  function Get-Download([string]$Url, [string]$OutFile) {
    $options = @{ Uri = $Url; OutFile = $OutFile; UseBasicParsing = $true }
    if ($PSVersionTable.PSVersion.Major -ge 7) { $options.SslProtocol = 'Tls12' }
    try { Invoke-WebRequest @options } catch { throw "Could not download $Url." }
  }

  # The user's own PATH (HKCU\Environment), read and written as it is stored: entries such as
  # %USERPROFILE%\bin stay unexpanded and the value keeps its kind.
  function Edit-UserPath([string]$Folder, [switch]$Remove) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    try {
      $had = $key.GetValueNames() -contains 'Path'
      $raw = ''
      $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
      if ($had) {
        $raw = [string]$key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        $kind = $key.GetValueKind('Path')
      }
      $entries = @($raw -split ';')
      $ours = @($entries | Where-Object { $_.TrimEnd('\') -ieq $Folder.TrimEnd('\') })
      if ($Remove) {
        if ($ours.Count -eq 0) { return $false }
        $kept = @($entries | Where-Object { $_.TrimEnd('\') -ine $Folder.TrimEnd('\') }) -join ';'
        if ($kept -eq '') { $key.DeleteValue('Path') } else { $key.SetValue('Path', $kept, $kind) }
      } else {
        if ($ours.Count -gt 0) { return $false }
        $added = $Folder
        if ($raw -ne '') { $added = "$raw;$Folder" }
        $key.SetValue('Path', $added, $kind)
      }
    } finally {
      $key.Close()
    }
    # Setting a variable through .NET tells open programs (Explorer, new terminals) that the
    # environment changed; this one is set and removed at once, so it leaves nothing.
    [Environment]::SetEnvironmentVariable('ZEROHEAD_INSTALL_NOTICE', '1', 'User')
    [Environment]::SetEnvironmentVariable('ZEROHEAD_INSTALL_NOTICE', $null, 'User')
    return $true
  }

  # What an update leaves beside the program: the one before it, the copy an update makes of it,
  # and the files of a download that was cut off. The copies of the data an update made
  # (<data folder>\updates) stay with the data.
  function Remove-UpdateLeftovers([string]$Dir) {
    foreach ($name in '.zerohead.previous.exe', '.zerohead.new.exe', '.zerohead.copy', '.zerohead.download', '.zerohead.previous', '.zerohead.new') {
      Remove-Item -LiteralPath (Join-Path $Dir $name) -Force -ErrorAction SilentlyContinue
    }
  }

  $savedProtocols = [Net.ServicePointManager]::SecurityProtocol
  $tmp = $null
  $new = $null
  try {
    # 1. This system: before anything else, as nothing below (not even -Uninstall) is for another.
    if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
      throw 'install.ps1 is for Windows. On Linux and macOS, run: curl -fsSL https://zerohead.app/install.sh | sh'
    }
    $removing = $false
    foreach ($option in $given) {
      if ("$option" -eq '-Uninstall') { $removing = $true } else { throw "Unknown option: $option. The only option is -Uninstall." }
    }
    $installDir = Join-Path $env:LOCALAPPDATA 'Programs\zerohead'
    if ($env:ZEROHEAD_INSTALL_DIR) { $installDir = $env:ZEROHEAD_INSTALL_DIR }
    $exe = Join-Path $installDir 'zerohead.exe'

    if ($removing) {
      if (-not (Test-Path -LiteralPath $exe)) {
        $task = $null
        try { $task = Get-ScheduledTask -TaskPath '\zerohead\' -TaskName $ServiceName -ErrorAction SilentlyContinue } catch { }
        if ($task) {
          throw "The zerohead program is gone from $installDir, but its service is still installed (the scheduled task \zerohead\$ServiceName). Remove the service with:`n`n  Unregister-ScheduledTask -TaskPath '\zerohead\' -TaskName '$ServiceName'`n`nYour data folder is left as it is."
        }
        Remove-UpdateLeftovers $installDir
        [void](Edit-UserPath $installDir -Remove)
        Say "zerohead is not installed in $installDir, so there is nothing to remove."
        $global:LASTEXITCODE = 0
        return
      }
      # This stops and removes the service and says where its data is.
      if ((Invoke-Program $exe @('service', 'uninstall')) -ne 0) {
        throw 'The service could not be removed (see above), so the program was kept.'
      }
      # The service's process may still hold the program for a moment after it stopped: try for
      # about 10 seconds.
      for ($try = 1; $true; $try++) {
        try {
          Remove-Item -LiteralPath $exe -Force
          break
        } catch {
          if ($try -ge 20) { throw "The service was removed, but $exe is still in use, so it was kept. Close what runs it, then run this again." }
          Start-Sleep -Milliseconds 500
        }
      }
      Remove-UpdateLeftovers $installDir
      if ((Edit-UserPath $installDir -Remove)) { Say "Removed $installDir from your PATH." }
      if (-not (Get-ChildItem -LiteralPath $installDir -Force | Select-Object -First 1)) {
        Remove-Item -LiteralPath $installDir -Force
      }
      Say "Removed $exe."
      $global:LASTEXITCODE = 0
      return
    }

    # 1. This processor: PROCESSOR_ARCHITEW6432 in a 32-bit PowerShell, PROCESSOR_ARCHITECTURE in
    # a 64-bit one, and the system's own value when the environment has neither.
    $arch = $env:PROCESSOR_ARCHITEW6432
    if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
    if (-not $arch) {
      try {
        $arch = [string](Get-ItemProperty -LiteralPath 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment' -Name PROCESSOR_ARCHITECTURE).PROCESSOR_ARCHITECTURE
      } catch { }
    }
    if (-not $arch) {
      throw 'zerohead runs on 64-bit x86 Windows (x64), and which processor this Windows has could not be read, so nothing was installed.'
    }
    if ($arch -ne 'AMD64') {
      throw "zerohead runs on 64-bit x86 Windows (x64), and this Windows is $arch, so nothing was installed."
    }

    # Downloads over TLS 1.2 (Windows PowerShell 5.1 may offer older versions otherwise). The
    # setting is the session's, so it is put back at the end.
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('zerohead-install-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null

    # 2. The latest release: lines of version=, file= and sha256=.
    $latest = Join-Path $tmp 'latest'
    Get-Download "$DownloadUrl/latest/$Platform" $latest
    $fields = @{}
    foreach ($line in [IO.File]::ReadAllLines($latest)) {
      $at = $line.IndexOf('=')
      if ($at -gt 0) { $fields[$line.Substring(0, $at)] = $line.Substring($at + 1) }
    }
    $version = [string]$fields['version']
    $file = [string]$fields['file']
    $expected = [string]$fields['sha256']
    if ($version -notmatch '^[0-9A-Za-z.+-]+$' -or $file -ne "zerohead-$version-$Platform.zip") {
      throw "The list of releases at $DownloadUrl could not be read."
    }
    if ($expected -cnotmatch '^[0-9a-f]{64}$') { throw "The list of releases at $DownloadUrl has no valid SHA-256." }

    # 3. The release, checked, then unpacked in the temporary folder.
    Say "Downloading zerohead $version..."
    $zip = Join-Path $tmp $file
    Get-Download "$DownloadUrl/releases/$version/$file" $zip
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
      throw "The download's SHA-256 does not match the published one, so nothing was installed. Try again later."
    }
    $unpacked = Join-Path $tmp 'unpacked'
    try { Expand-Archive -LiteralPath $zip -DestinationPath $unpacked } catch { throw 'The release could not be unpacked, so nothing was installed.' }
    $program = Join-Path $unpacked "zerohead-$version-$Platform\zerohead.exe"
    if (-not (Test-Path -LiteralPath $program -PathType Leaf)) { throw 'The release has no zerohead.exe in it, so nothing was installed.' }

    # 4. The program: copied beside the old one and checked there (where it will run), then put in
    # its place. The old one, which may be running, is renamed out of the way first.
    New-Item -ItemType Directory -Force -Path $installDir | Out-Null
    $new = Join-Path $installDir '.zerohead.new.exe'
    Copy-Item -LiteralPath $program -Destination $new -Force
    if ((Invoke-Program $new @('--version') -Quiet) -ne 0) {
      throw "zerohead $version does not run on this computer (an antivirus may have stopped it), so nothing was installed."
    }
    $previous = Join-Path $installDir '.zerohead.previous.exe'
    if (Test-Path -LiteralPath $exe) {
      if (Test-Path -LiteralPath $previous) {
        try { Remove-Item -LiteralPath $previous -Force } catch { throw "An older zerohead ($previous) is still running. Stop it, then run this again." }
      }
      Move-Item -LiteralPath $exe -Destination $previous
    }
    try {
      Move-Item -LiteralPath $new -Destination $exe
    } catch {
      if (Test-Path -LiteralPath $previous) { Move-Item -LiteralPath $previous -Destination $exe }
      throw "zerohead $version could not be put in $installDir, so the program there is unchanged."
    }
    $new = $null
    Say "Installed zerohead $version as $exe."
    if ((Edit-UserPath $installDir)) {
      Say "Added $installDir to your PATH. Terminals you open from now on find zerohead."
    }
    if (-not (@($env:Path -split ';') -contains $installDir)) { $env:Path = "$env:Path;$installDir" }
    Say ''

    # 5. The service. It keeps the data folder and port it had, and prints the address and the
    # pairing link.
    if ((Invoke-Program $exe @('service', 'install')) -ne 0) {
      Say ''
      throw "zerohead is installed, but its service did not start (see above). You can start it yourself with: & '$exe' serve"
    }
    $global:LASTEXITCODE = 0
  } catch {
    Write-Host $_.Exception.Message -ForegroundColor Red
    $global:LASTEXITCODE = 1
  } finally {
    [Net.ServicePointManager]::SecurityProtocol = $savedProtocols
    if ($new) { Remove-Item -LiteralPath $new -Force -ErrorAction SilentlyContinue }
    if ($tmp) { Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue }
  }
}
