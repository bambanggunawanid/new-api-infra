# Installs the command line program `blance` for Windows into your own folder. No administrator is needed.
#
#   irm @SITE@/install.ps1 | iex
#
# To remove it:  $env:BLANCE_UNINSTALL = 1; irm @SITE@/install.ps1 | iex
# $env:BLANCE_BIN chooses another folder than %LOCALAPPDATA%\Programs\blance.
# The version and the checksums below were written into this file by the website, from a file that we sign.

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'

    $version = '@VERSION@'
    $base = '@BASE@'
    # checksum, two spaces, file name
    $sums = '@SUMS@'

    function Stop-Install([string] $why) { throw "Not installed: $why" }

    if ($version -like '*@*') { Stop-Install 'get this script from the website, not from the source code' }
    if (-not $base.StartsWith('https://')) { Stop-Install 'the address does not start with https' }

    $bin = if ($env:BLANCE_BIN) { $env:BLANCE_BIN } else { Join-Path $env:LOCALAPPDATA 'Programs\blance' }
    $program = Join-Path $bin 'blance.exe'
    $mark = Join-Path $bin '.blance-from-script'
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $folders = @("$userPath" -split ';' | Where-Object { $_ })

    if ($env:BLANCE_UNINSTALL) {
        $env:BLANCE_UNINSTALL = $null
        Remove-Item -Force -ErrorAction SilentlyContinue $program, $mark
        [Environment]::SetEnvironmentVariable('Path', (($folders | Where-Object { $_ -ne $bin }) -join ';'), 'User')
        Write-Host "Removed $program. Your settings and conversations are still there."
        return
    }

    $processor = switch ("$([Runtime.InteropServices.RuntimeInformation]::OSArchitecture)") {
        'X64' { 'x86_64' }
        'Arm64' { 'aarch64' }
        default { Stop-Install "there is no program for the processor $_" }
    }
    $file = "blance-$version-windows-$processor.zip"
    $wanted = $sums -split "`r?`n" | ForEach-Object {
        $part = $_ -split '\s+'
        if ($part.Count -ge 2 -and $part[1] -eq $file) { $part[0] }
    }
    if (-not $wanted) { Stop-Install "version $version has no file $file" }

    $temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid().ToString())
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        Write-Host "Loading $file"
        # Windows PowerShell 5 does not offer TLS 1.2 by itself.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $zip = Join-Path $temp $file
        try { Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $zip }
        catch { Stop-Install "the file could not be loaded from $base. Try again in a few minutes" }
        if ((Get-FileHash -Algorithm SHA256 $zip).Hash -ne $wanted) {
            Stop-Install 'the file is damaged or was changed on the way: its checksum is wrong'
        }
        Expand-Archive -Path $zip -DestinationPath $temp
        New-Item -ItemType Directory -Force -Path $bin | Out-Null
        # A running program cannot be overwritten on Windows, but it can be moved aside.
        $old = "$program.old"
        Remove-Item -Force -ErrorAction SilentlyContinue $old
        if (Test-Path $program) { Move-Item -Force $program $old }
        Copy-Item (Join-Path $temp 'blance.exe') $program
        Remove-Item -Force -ErrorAction SilentlyContinue $old
        # `blance update` replaces the program only where this file lies.
        Set-Content -Path $mark -Value $version
    }
    finally { Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $temp }

    if ($folders -notcontains $bin) {
        [Environment]::SetEnvironmentVariable('Path', (($folders + $bin) -join ';'), 'User')
        $env:Path = "$env:Path;$bin"
    }
    Write-Host "Installed blance $version in $bin."
    Write-Host 'Start with: blance login    (in windows that were already open: open a new one first)'
    Write-Host 'To remove it: $env:BLANCE_UNINSTALL = 1; then run the same line again'
}
