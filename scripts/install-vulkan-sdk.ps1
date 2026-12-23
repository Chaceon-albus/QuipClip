# Installs the Vulkan SDK that a build of QuipClip for Windows needs (ADR 092).
#
# The build script of the transcribe.cpp crate compiles the Vulkan backend. It needs the
# headers, the import library and the shader compiler of the SDK, and it finds them through
# the variable VULKAN_SDK. The Windows runner of GitHub has no Vulkan SDK.
#
# The Windows jobs of ci.yml and release.yml run this script before their first cargo step:
#
#   ./scripts/install-vulkan-sdk.ps1
#
# The script downloads the installer of LunarG to the temporary folder of the runner, and it
# compares the SHA-256 with the pinned value before it starts the installer. It accepts the
# licence of the SDK. The option copy_only=1 makes the installer only copy the files: it sets
# no variable of the system. The installer still adds the SDK to the installed apps of the
# user. The script then writes VULKAN_SDK to the file of GITHUB_ENV, so the later steps of the
# job have the variable.
#
# A person can test the script with an installer that is on the disk, and with a folder that
# is new. The installer must have the pinned SHA-256 too. The second command removes the SDK
# and its entry in the installed apps. It leaves only itself in the folder:
#
#   ./scripts/install-vulkan-sdk.ps1 -Installer <file> -Destination <folder>
#   <folder>\maintenancetool.exe purge --confirm-command
#
# To raise the version:
#
# 1. Download the new installer from https://vulkan.lunarg.com/sdk/home#windows. Make sure
#    that Windows shows a valid signature of LunarG on it.
# 2. Change the three values below: the version, the size, and the SHA-256 that
#    `Get-FileHash <file>` gives. ADR 092 names the version too. The notices file
#    src-tauri/resources/licenses/transcribe-cpp.txt also names it, and quotes the headers of the
#    SDK. Compare it with the new headers.
# 3. Test the script with that installer, as above.
#
# cargo does not see a change of the SDK. So the key of the Rust cache in ci.yml has the hash of
# this script, and CI builds the library again after each change here. release.yml has no cache.
# On your own computer, run `cargo clean -p transcribe-cpp-sys` in src-tauri after you change the
# SDK, and again with `--release` for a release build.

#Requires -Version 7.4

[CmdletBinding()]
param(
  # The folder that gets the SDK. It must not exist, or it must be empty.
  [string] $Destination,
  # An installer that is on the disk. Without it, the script downloads the installer.
  [string] $Installer
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# The progress bar makes Invoke-WebRequest slow, and the log of a job cannot show it.
$ProgressPreference = 'SilentlyContinue'

$version = '1.4.370.0'
$size = 277555992
$sha256 = '05b984f7279c82b5e4cee9db326ade1f759230fa07a37f5f1f486f158f3a4102'

$fileName = "vulkansdk-windows-X64-$version.exe"
$url = "https://sdk.lunarg.com/sdk/download/$version/windows/$fileName"

# Stops the script and the job. The first line makes GitHub show the message on the run.
function Stop-Install([string] $Message) {
  Write-Host "::error::$Message"
  throw $Message
}

$temporary = $env:RUNNER_TEMP ? $env:RUNNER_TEMP : [System.IO.Path]::GetTempPath()

if (-not $Destination) {
  $Destination = Join-Path $temporary "vulkan-sdk-$version"
}
# The installer and VULKAN_SDK need a full path. The end has no backslash, because a backslash
# before the closing quotation mark would escape that mark in the command line below.
$Destination = $PSCmdlet.GetUnresolvedProviderPathFromPSPath($Destination).TrimEnd('\')
# The installer refuses a folder that holds an SDK, and old files would hide a file that the
# new version lacks.
if ((Test-Path -LiteralPath $Destination) -and (Get-ChildItem -LiteralPath $Destination -Force)) {
  Stop-Install "The folder $Destination is not empty. Give a new folder for the Vulkan SDK."
}

if ($Installer) {
  $Installer = (Resolve-Path -LiteralPath $Installer).ProviderPath
} else {
  $Installer = Join-Path $temporary $fileName
  # The loop also covers a connection that breaks or stops in the middle of the file.
  # -MaximumRetryCount covers only an error that the server reports before the file.
  $attempts = 3
  for ($attempt = 1; $attempt -le $attempts; $attempt++) {
    Write-Host "Downloading $url, attempt $attempt of $attempts."
    try {
      Invoke-WebRequest -Uri $url -OutFile $Installer -ConnectionTimeoutSeconds 30 `
        -OperationTimeoutSeconds 60
      break
    } catch {
      if ($attempt -eq $attempts) {
        Stop-Install "The download of $url failed: $_"
      }
      Write-Host "The download failed: $_"
      Start-Sleep -Seconds 10
    }
  }
}

# The check comes before the start of the installer, so a file that LunarG or a person changed
# never runs.
$actualSize = (Get-Item -LiteralPath $Installer).Length
$actualSha256 = (Get-FileHash -LiteralPath $Installer -Algorithm SHA256).Hash.ToLowerInvariant()
if ($actualSha256 -ne $sha256) {
  Stop-Install ("$Installer is not the pinned installer of the Vulkan SDK $version. " +
    "It has $actualSize bytes and the SHA-256 $actualSha256, " +
    "not $size bytes and the SHA-256 $sha256.")
}
Write-Host "The SHA-256 of $Installer is correct."

# The installer holds the SDK, but it also reads a list of more components from a server of
# LunarG. An empty list on the disk takes the place of that server. So each file of the SDK
# comes from the installer with the pinned SHA-256.
$repository = Join-Path $temporary 'vulkan-sdk-empty-repository'
New-Item -ItemType Directory -Path $repository -Force | Out-Null
Set-Content -LiteralPath (Join-Path $repository 'Updates.xml') -Encoding utf8 -Value @'
<Updates>
 <ApplicationName>{AnyApplication}</ApplicationName>
 <ApplicationVersion>1.0.0</ApplicationVersion>
 <Checksum>false</Checksum>
</Updates>
'@

# The installer is a GUI program, so PowerShell waits for its end only with -Wait. With the
# word `install` it shows no window. Start-Process does not quote an argument, so the path has
# its own quotation marks. The URI of the repository has no space.
$arguments = @(
  '--root', "`"$Destination`"",
  '--set-temp-repository', ([System.Uri] $repository).AbsoluteUri,
  '--accept-licenses', '--default-answer', '--confirm-command',
  'install', 'copy_only=1'
)
$process = Start-Process -FilePath $Installer -ArgumentList $arguments -Wait -PassThru
if ($process.ExitCode -ne 0) {
  Stop-Install "The installer of the Vulkan SDK $version ended with the exit code $($process.ExitCode)."
}

# The files that the build of ggml-vulkan reads: the shader compiler, the headers of Vulkan-Hpp,
# the import library, and SPIRV-Headers with its CMake package.
$required = @(
  'Bin\glslc.exe',
  'Include\vulkan\vulkan.hpp',
  'Lib\vulkan-1.lib',
  'Include\spirv\unified1\spirv.hpp',
  'Lib\cmake\SPIRV-Headers\SPIRV-HeadersConfig.cmake'
)
foreach ($file in $required) {
  if (-not (Test-Path -LiteralPath (Join-Path $Destination $file) -PathType Leaf)) {
    Stop-Install "The Vulkan SDK $version in $Destination has no $file."
  }
}
Write-Host "The Vulkan SDK $version is in $Destination."

if ($env:GITHUB_ENV) {
  Add-Content -LiteralPath $env:GITHUB_ENV -Value "VULKAN_SDK=$Destination" -Encoding utf8
} else {
  Write-Host "GITHUB_ENV is not set. Set VULKAN_SDK to $Destination for a build."
}
