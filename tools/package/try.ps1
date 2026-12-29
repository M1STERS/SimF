<#
Tries the files of a release (cargo xtask package --msi): the sums, the portable ZIP, and the
installer from its installation to its uninstallation. It is for a computer without SimF, such as
GitHub's: it stops if SimF is installed or the user has settings of it.
#>
param(
    [Parameter(Mandatory)][string]$Release,
    # Installers of the same files, to try updates with: the same version or a higher one, and the
    # last a higher one.
    [string[]]$Then = @()
)

$ErrorActionPreference = 'Stop'
$Release = (Resolve-Path $Release).Path
$installed = Join-Path $env:LOCALAPPDATA 'Programs\SimF'
$settings = Join-Path $env:APPDATA 'SimF'
$menu = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\SimF.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('Desktop')) 'SimF.lnk'
$work = Join-Path ([IO.Path]::GetTempPath()) ('simf-try-' + [guid]::NewGuid())

function Confirm-That([bool]$Is, [string]$What) {
    if (-not $Is) { throw "FAILED: $What" }
    Write-Output "ok: $What"
}

function Invoke-Installer([string[]]$Arguments, [int]$Ends = 0) {
    $done = Start-Process msiexec.exe -ArgumentList $Arguments -Wait -PassThru
    if ($done.ExitCode -ne $Ends) {
        Get-Content $script:log -Tail 60 -ErrorAction SilentlyContinue
        throw "msiexec ended with $($done.ExitCode)"
    }
}

# A divider: 10 V over two equal resistors gives 5 V.
function Test-Program([string]$Folder) {
    $netlist = Join-Path $work 'divider.cir'
    Set-Content $netlist "divider`nV1 in 0 10`nR1 in out 1k`nR2 out 0 1k`n.op`n.end" -Encoding ascii
    $said = (& (Join-Path $Folder 'simf.exe') run $netlist | Out-String)
    Confirm-That (($LASTEXITCODE -eq 0) -and ($said -match 'V\(out\)\s+5 V')) 'simf.exe runs a circuit'
}

# SimF in Windows' lists of what is installed: the user's and the computer's two. Not every computer
# has all of them, and Windows chooses the one.
function Get-Listed {
    'HKCU:\Software', 'HKLM:\SOFTWARE', 'HKLM:\SOFTWARE\WOW6432Node' |
        ForEach-Object { "$_\Microsoft\Windows\CurrentVersion\Uninstall" } |
        Where-Object { Test-Path $_ } |
        ForEach-Object { Get-ItemProperty "$_\*" } |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq 'SimF' }
}

# The window that the installer opened: it stays, and is SimF's and not the box of a message.
function Test-Window {
    Start-Sleep 20
    $open = @(Get-Process simf-gui -ErrorAction SilentlyContinue)
    $titles = ($open | ForEach-Object MainWindowTitle) -join ', '
    Write-Output "its windows: $titles"
    Confirm-That (($open.Count -eq 1) -and ($titles -match 'SimF') -and ($titles -ne 'SimF message')) 'SimF opens'
    $open | Stop-Process
    $open | Wait-Process -Timeout 30
    # It leaves settings only as it is closed by its user, or changed.
    Remove-Item -Recurse $settings -ErrorAction SilentlyContinue
}

if ((Test-Path $installed) -or (Test-Path $settings)) {
    throw "SimF is installed here, or was used: this is for a computer without it"
}
New-Item -ItemType Directory $work | Out-Null
$script:log = Join-Path $work 'msi.log'
try {
    foreach ($line in Get-Content (Join-Path $Release 'SHA256SUMS.txt')) {
        $sum, $name = $line -split '  ', 2
        $real = (Get-FileHash (Join-Path $Release $name) -Algorithm SHA256).Hash
        Confirm-That ($real -eq $sum) "the sum of $name"
    }

    $zip = Get-Item (Join-Path $Release '*-portable.zip')
    Expand-Archive $zip $work
    $portable = (Get-Item (Join-Path $work 'SimF-*')).FullName
    Test-Program $portable
    Confirm-That (Test-Path (Join-Path $portable 'SimF-data')) 'the portable one has its folder'
    Confirm-That (-not (Test-Path (Join-Path $portable 'installed.txt'))) 'and no mark of the installer'

    $msi = @(Get-Item (Join-Path $Release '*.msi'))
    Confirm-That ($msi.Count -eq 1) 'there is one installer'
    $msi = $msi[0].FullName
    $first = $msi
    # With the least windows that still open SimF at the end, as a double click does.
    Invoke-Installer '/i', "`"$msi`"", '/qr', '/l*v', "`"$log`""
    $names = 'simf-gui.exe', 'simf.exe', 'LICENSE.txt', 'THIRD-PARTY-LICENSES.html', 'installed.txt'
    foreach ($name in $names) {
        Confirm-That (Test-Path (Join-Path $installed $name)) "$name is installed"
    }
    $to = (New-Object -ComObject WScript.Shell).CreateShortcut($menu).TargetPath
    Confirm-That ((Test-Path $menu) -and ($to -eq (Join-Path $installed 'simf-gui.exe'))) 'the Start menu opens SimF'
    $to = (New-Object -ComObject WScript.Shell).CreateShortcut($desktop).TargetPath
    Confirm-That ((Test-Path $desktop) -and ($to -eq (Join-Path $installed 'simf-gui.exe'))) 'so does the desktop'
    $open = (Get-ItemProperty 'HKCU:\Software\Classes\SimF.Schematic\shell\open\command').'(default)'
    Confirm-That ($open -like "*$installed\simf-gui.exe*%1*") '.simf files open with it'
    Test-Window
    Test-Program $installed

    foreach ($next in $Then) {
        $next = (Resolve-Path $next).Path
        Invoke-Installer '/i', "`"$next`"", '/qn', '/l*v', "`"$log`""
        Test-Program $installed
        Confirm-That (Test-Path (Join-Path $installed 'installed.txt')) 'an update keeps the mark of the installer'
        $there = @(Get-Listed)
        Write-Output "Windows lists it in: $($there.PSParentPath -join ', ')"
        Confirm-That ($there.Count -eq 1) 'and takes the place of the older version'
        foreach ($name in $names) {
            Confirm-That (Test-Path (Join-Path $installed $name)) "$name is still there"
        }
        Confirm-That (Test-Path $desktop) 'and so is the shortcut on the desktop'
        $msi = $next
    }

    if ($Then.Count -gt 0) {
        # An older version does not take the place of a newer one (1603: the installation failed).
        $newer = (Get-Listed).DisplayVersion
        Invoke-Installer '/i', "`"$first`"", '/qn', '/l*v', "`"$log`"" -Ends 1603
        Confirm-That ((Get-Listed).DisplayVersion -eq $newer) "the older version is refused, and $newer stays"
        Test-Program $installed

        # The desktop shortcut: yes outlives a repair and an update, and no an update.
        Invoke-Installer '/x', "`"$msi`"", '/qn', '/l*v', "`"$log`""
        Invoke-Installer '/i', "`"$first`"", '/qn', '/l*v', "`"$log`""
        Invoke-Installer '/fa', "`"$first`"", '/qn', '/l*v', "`"$log`""
        Invoke-Installer '/i', "`"$msi`"", '/qn', '/l*v', "`"$log`""
        Confirm-That (Test-Path $desktop) 'a repair and an update keep the shortcut on the desktop'
        Invoke-Installer '/x', "`"$msi`"", '/qn', '/l*v', "`"$log`""
        Invoke-Installer '/i', "`"$first`"", '/qn', 'DESKTOP=0', '/l*v', "`"$log`""
        Confirm-That (-not (Test-Path $desktop)) 'without it, there is none'
        Invoke-Installer '/i', "`"$msi`"", '/qn', '/l*v', "`"$log`""
        Confirm-That (-not (Test-Path $desktop)) 'and none after an update'
    }

    # What the user has stays.
    New-Item -ItemType Directory $settings | Out-Null
    Set-Content (Join-Path $settings 'settings.toml') '# kept'
    Invoke-Installer '/x', "`"$msi`"", '/qn', '/l*v', "`"$log`""
    Confirm-That (-not (Test-Path $installed)) 'the uninstall takes its folder away'
    Confirm-That (-not (Test-Path $menu)) 'and its Start menu entry'
    Confirm-That (-not (Test-Path $desktop)) 'and its shortcut on the desktop'
    Confirm-That (-not (Test-Path 'HKCU:\Software\Classes\SimF.Schematic')) 'and its file type'
    Confirm-That (Test-Path (Join-Path $settings 'settings.toml')) 'and leaves the settings'
    Remove-Item -Recurse $settings
}
finally {
    Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
}
