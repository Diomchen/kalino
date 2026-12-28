# Kalino on Windows in one line, its compiled programs, with no administrator:
#     powershell -ExecutionPolicy ByPass -c "irm <this file's raw address> | iex"
# It finds the newest Windows package in the release's SHA256SUMS, downloads it, checks it against its SHA-256, unpacks
# it into its folder of versions, %LOCALAPPDATA%\Kalino\<version>\ by default, and puts that version's folder on the
# user's PATH in place of an earlier version's. Run it again to update, or to mend an install that lost a file; the old
# version stays until removed. Kalino's settings, keys and records are kalino's to keep, in its own folder
# (%LOCALAPPDATA%\Kalino, or the one KALINO_HOME names): nothing here writes or moves them. The programs into a folder
# of one's own, kept in the user's KALINO_INSTALL_DIR for every later run of this (the versions an earlier install put
# in %LOCALAPPDATA%\Kalino go then, each the files its record lists; the default named again takes the variable away):
#     $env:KALINO_INSTALL_DIR='D:\Kalino'; irm https://heykalino.com/install.ps1 | iex
# To remove Kalino: take its version's folder off the user's PATH, delete its folder of versions and Kalino's folder,
# and the user's KALINO_INSTALL_DIR and KALINO_HOME where they are set.
#   KALINO_INSTALL_DIR  the folder the versions go into, each in <version>\ (Kalino's folder by default; kalino update
#                 names the one its version is in)
#   KALINO_HOME   Kalino's folder, its settings, keys and records in it (%LOCALAPPDATA%\Kalino by default); the
#                 versions go there too unless KALINO_INSTALL_DIR names another
#   KALINO_FROM   where the release is: a URL or a folder with SHA256SUMS and the packages (GitHub's latest release by
#                 default)
#   KALINO_NEWEST set: the newest version for this system is said, and nothing is installed (kalino update asks so)
# It all runs in a block of its own, and nothing calls exit: run by iex in the user's own PowerShell, it leaves that
# PowerShell's preferences and functions as they were, and an exit would close it. Plain ASCII: Windows PowerShell 5.1
# reads a file with no byte order mark in the system's code page.

& {

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'      # Invoke-WebRequest's progress bar makes a download many times slower
$Record = 'installed.txt'                     # in an install's folder: its package's SHA-256, then the files it put

function Get-ReleaseFile([string]$From, [string]$Name, [string]$Work) {
    $out = Join-Path $Work $Name
    if ($From -match '^https?://') {
        Invoke-WebRequest -UseBasicParsing -Uri "$From/$Name" -OutFile $out
    } else {
        Copy-Item -LiteralPath (Join-Path $From $Name) -Destination $out
    }
    $out
}

# The newest package for the platform in a release's SHA256SUMS: its SHA-256, its name and its version. The lines go by
# their names, where 0.10.0 comes before 0.9.0, so they are put in the order of their versions.
function Find-Package([string]$Sums, [string]$Platform) {
    $pattern = "^([0-9a-f]{64})  (kalino-([0-9]+(\.[0-9]+)+)-$Platform\.zip)$"
    $found = foreach ($line in Get-Content -LiteralPath $Sums) {
        if ($line -match $pattern) {
            [pscustomobject]@{ Sha = $Matches[1]; Name = $Matches[2]; Version = $Matches[3]; Order = [version]$Matches[3] }
        }
    }
    $found | Sort-Object Order | Select-Object -Last 1
}

# Whether the folder holds all that the package with this SHA-256 put there: what it wrote down there, every file of it.
function Test-Whole([string]$Folder, [string]$Sha) {
    $written = Join-Path $Folder $Record
    if (-not (Test-Path -LiteralPath $written -PathType Leaf)) { return $false }
    $lines = @(Get-Content -LiteralPath $written)
    if ($lines.Count -lt 2 -or $lines[0] -ne $Sha) { return $false }
    foreach ($file in $lines[1..($lines.Count - 1)]) {
        if (-not (Test-Path -LiteralPath (Join-Path $Folder $file) -PathType Leaf)) { return $false }
    }
    $true
}

# The package unpacked beside the folder it goes to, on the same drive, then put in its place by a rename: a run cut
# short leaves no folder half made, and the system's temporary folder may be on another drive, where Windows PowerShell
# moves no folder. An install there before, one that lost a file, is moved aside first and removed after.
function Install-Folder([string]$Zip, [string]$Folder, [string]$Sha) {
    $parent = Split-Path -Parent $Folder
    New-Item -ItemType Directory -Path $parent -Force | Out-Null
    $unpacked = Join-Path $parent ((Split-Path -Leaf $Folder) + '.unpacking-' + [guid]::NewGuid())
    $aside = Join-Path $parent ((Split-Path -Leaf $Folder) + '.replaced-' + [guid]::NewGuid())
    try {
        Expand-Archive -LiteralPath $Zip -DestinationPath $unpacked
        $root = (Get-Item -LiteralPath $unpacked).FullName
        $files = @(Get-ChildItem -LiteralPath $root -Recurse -File -Force | ForEach-Object { $_.FullName.Substring($root.Length + 1) })
        Set-Content -LiteralPath (Join-Path $root $Record) -Value (@($Sha) + $files) -Encoding Ascii
        if (Test-Path -LiteralPath $Folder) {
            try {
                Move-Item -LiteralPath $Folder -Destination $aside
            } catch {
                throw "$Folder is in use: close Kalino, then run this again."
            }
        }
        try {
            Move-Item -LiteralPath $unpacked -Destination $Folder
        } catch {
            if (Test-Path -LiteralPath $aside) { Move-Item -LiteralPath $aside -Destination $Folder }     # as it was
            throw
        }
    } finally {
        foreach ($left in @($unpacked, $aside)) {
            if (Test-Path -LiteralPath $left) { Remove-Item -LiteralPath $left -Recurse -Force -ErrorAction SilentlyContinue }
        }
    }
}

# A folder as Windows names it: a relative one from where this PowerShell is, and without the \\?\ in front that a
# program's own path has (kalino update hands over the folder its version is in so).
function Get-PlainFolder([string]$Path) {
    $plain = $Path -replace '^\\\\\?\\UNC\\', '\\' -replace '^\\\\\?\\', ''
    $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($plain)
}

# Whether the two folders are one: named alike, as Windows compares names (letters in either case), or, both there, a
# file made in the one seen in the other (a junction or a link leads from one to the other).
function Test-SameFolder([string]$A, [string]$B) {
    if ($A.TrimEnd('\') -eq $B.TrimEnd('\')) { return $true }
    if (-not (Test-Path -LiteralPath $A -PathType Container) -or -not (Test-Path -LiteralPath $B -PathType Container)) {
        return $false
    }
    $name = '.kalino-' + [guid]::NewGuid()
    try {
        New-Item -ItemType File -Path (Join-Path $A $name) | Out-Null
        Test-Path -LiteralPath (Join-Path $B $name)
    } catch {
        $false
    } finally {
        Remove-Item -LiteralPath (Join-Path $A $name) -Force -ErrorAction SilentlyContinue
    }
}

# Whether a folder on the PATH is a version an installer put in one of the folders of versions: named as a version is,
# in one of them. Its name alone is read: a folder on the PATH may be on a drive that is slow to answer, or gone.
function Test-Version([string]$Entry, [string[]]$Versions) {
    $path = $Entry.TrimEnd('\')
    $at = $path.LastIndexOf('\')
    if ($at -lt 0 -or $path.Substring($at + 1) -notmatch '^[0-9]+(\.[0-9]+)+$') { return $false }
    $parent = $path.Substring(0, $at)
    @($Versions | Where-Object { $_.TrimEnd('\') -eq $parent }).Count -gt 0
}

# The user's PATH (the registry's, its %VARIABLES% kept as written) with this version's folder first and none of an
# earlier version's in the folders of versions given; running programs are told the environment changed.
function Set-UserPath([string]$Folder, [string[]]$Versions) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')       # opened to write, made if missing
    $old = $key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $kept = @($old -split ';' | Where-Object { $_ -and -not (Test-Version $_ $Versions) })
    $key.SetValue('Path', ((@($Folder) + $kept) -join ';'), [Microsoft.Win32.RegistryValueKind]::ExpandString)
    $key.Close()
    [Environment]::SetEnvironmentVariable('KALINO_INSTALLED', '1', 'User')     # setting one broadcasts the change
    [Environment]::SetEnvironmentVariable('KALINO_INSTALLED', $null, 'User')
}

# KALINO_INSTALL_DIR kept in the user's environment, as the PATH is, so that a later run of this puts the versions
# where they are: the folder given, or none for the default one (an empty one removes the variable); running programs
# are told the environment changed.
function Set-UserInstallDir([string]$Folder) {
    if ("$([Environment]::GetEnvironmentVariable('KALINO_INSTALL_DIR', 'User'))" -ne $Folder) {
        [Environment]::SetEnvironmentVariable('KALINO_INSTALL_DIR', $Folder, 'User')
    }
}

# The versions an earlier install put in the folder $Versions gone, now that they go into another. Of each (a
# folder with a record), the files its record lists; then the record, once none of them is left (a program running from
# there stays, and goes at a later install); then each folder they were in that is empty now, and $Versions too
# ([IO.Directory]::Delete removes a folder only when it is empty, and asks nothing). What a record does not list stays,
# and the folder it is in. What cannot be removed stays as it is: Kalino is installed already.
function Remove-Earlier([string]$Versions) {
    if (-not (Test-Path -LiteralPath $Versions -PathType Container)) { return }
    foreach ($earlier in @(Get-ChildItem -LiteralPath $Versions -Directory -Force)) {
        try {
            $within = $earlier.FullName
            $written = Join-Path $within $Record
            if (-not (Test-Path -LiteralPath $written -PathType Leaf)) { continue }
            # the files listed, those in its folder alone (none with .. in its path, none from a drive's root)
            $files = @(Get-Content -LiteralPath $written | Select-Object -Skip 1 | Where-Object {
                $_ -and -not (($_ -split '[\\/]') -contains '..') -and -not ([IO.Path]::IsPathRooted($_))
            })
            foreach ($file in $files) {
                $path = Join-Path $within $file
                if (Test-Path -LiteralPath $path -PathType Leaf) { Remove-Item -LiteralPath $path -Force -ErrorAction SilentlyContinue }
            }
            if (-not @($files | Where-Object { Test-Path -LiteralPath (Join-Path $within $_) }).Count) {
                Remove-Item -LiteralPath $written -Force -ErrorAction SilentlyContinue
            }
            # the folders the files were in, each after those in it
            $folders = @($files | ForEach-Object {
                $at = $_.Replace('/', '\')
                while (($i = $at.LastIndexOf('\')) -gt 0) {
                    $at = $at.Substring(0, $i)
                    $at
                }
            } | Sort-Object -Unique | Sort-Object Length -Descending)
            foreach ($folder in $folders) {
                try { [IO.Directory]::Delete((Join-Path $within $folder)) } catch { }
            }
            try { [IO.Directory]::Delete($within) } catch { }
        } catch { }
    }
    try { [IO.Directory]::Delete($Versions) } catch { }
}

function Install-Kalino {
    $from = if ($env:KALINO_FROM) { $env:KALINO_FROM } else { 'https://github.com/anycua/kalino/releases/latest/download' }
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    if ($arch -notin @('AMD64', 'ARM64')) { throw "Kalino's Windows programs are built for x86_64; this computer is $arch." }
    $platform = 'windows-x86_64'
    $protocols = [Net.ServicePointManager]::SecurityProtocol
    $work = Join-Path ([IO.Path]::GetTempPath()) ('kalino-' + [guid]::NewGuid())
    New-Item -ItemType Directory -Path $work | Out-Null
    try {
        # Windows PowerShell 5.1 offers what an old .NET did, which GitHub turns away: TLS 1.2 is added to it for this
        # run (the system's own choice, where that is what it goes by, has it already)
        if ($protocols -ne 0 -and -not ($protocols -band [Net.SecurityProtocolType]::Tls12)) {
            [Net.ServicePointManager]::SecurityProtocol = $protocols -bor [Net.SecurityProtocolType]::Tls12
        }
        $sums = Get-ReleaseFile $from 'SHA256SUMS' $work
        $package = Find-Package $sums $platform
        if (-not $package) { throw "The release at $from has no package for $platform." }
        $version = $package.Version
        if ($env:KALINO_NEWEST) {
            Write-Output $version
            return
        }
        # Kalino's folder (KALINO_HOME, else the default one), kalino's to keep, and the folder of versions:
        # KALINO_INSTALL_DIR, else the one the user's environment keeps (a terminal opened before it was kept has it
        # not), else Kalino's folder
        $local = Join-Path $env:LOCALAPPDATA 'Kalino'
        $own = if ($env:KALINO_HOME) { Get-PlainFolder $env:KALINO_HOME } else { $local }
        $named = $env:KALINO_INSTALL_DIR
        if (-not $named) { $named = [Environment]::GetEnvironmentVariable('KALINO_INSTALL_DIR', 'User') }
        $versions = if ($named) { Get-PlainFolder $named } else { $own }
        $folder = Join-Path $versions $version
        # a folder of the version's name with no record in it is not Kalino's (the folder named may be one of the
        # user's)
        if ((Test-Path -LiteralPath $folder) -and -not (Test-Path -LiteralPath (Join-Path $folder $Record) -PathType Leaf)) {
            throw "$folder is not Kalino's (it has no $Record): move it, or set KALINO_INSTALL_DIR to another folder."
        }
        if (Test-Whole $folder $package.Sha) {
            Write-Output "Kalino $version is already here."
        } else {
            if ($from -match '^https?://') {
                Write-Output "Downloading Kalino $version for $platform..."
            } else {
                Write-Output "Installing Kalino $version for $platform from $from..."
            }
            $zip = Get-ReleaseFile $from $package.Name $work
            if ((Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLower() -ne $package.Sha) {
                throw "$($package.Name) did not come as the release has it (its SHA-256 differs)."
            }
            Install-Folder $zip $folder $package.Sha
        }
        # the versions of every folder an earlier install may have put them in leave the PATH (the one the user's
        # KALINO_INSTALL_DIR named before too); asked with the folder of versions there
        $previous = [Environment]::GetEnvironmentVariable('KALINO_INSTALL_DIR', 'User')
        $earlier = @(@($versions, $local, $own, $previous) | Where-Object { $_ })
        Set-UserPath $folder $earlier
        $kept = if (Test-SameFolder $versions $own) { '' } else { $versions }
        Set-UserInstallDir $kept
        $env:Path = "$folder;$env:Path"
        if (-not (Test-SameFolder $versions $local)) { Remove-Earlier $local }
        Write-Output "Kalino $version is in $folder, on your PATH. In a new terminal, run: kalino"
    } finally {
        [Net.ServicePointManager]::SecurityProtocol = $protocols
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}

Install-Kalino

}
