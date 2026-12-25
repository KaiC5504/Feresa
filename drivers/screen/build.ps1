# Builds the virtual display's driver and signs it with a certificate made for this one build.
# The key is deleted right after, so what a device is asked to trust can never sign anything else.
param(
    [Parameter(Mandatory)] [string] $Out,
    [string] $Version = '1.0.0.0',
    [string] $Wdk = 'D:\Apps\Dev\WDK\10.0.26100.6584'
)
$ErrorActionPreference = 'Stop'
$sdk = '10.0.26100.0'
$umdf = '2.25'
$kit = "$Wdk\c"

function Invoke-Tool([string] $Name, [string[]] $With) {
    & $Name @With | Out-Host
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $Name) failed with $LASTEXITCODE" }
}

$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -products * -latest -property installationPath
cmd /c "`"$vs\VC\Auxiliary\Build\vcvars64.bat`" $sdk >nul && set" | ForEach-Object {
    if ($_ -match '^(PATH|INCLUDE|LIB|LIBPATH)=(.*)$') { Set-Item "env:$($Matches[1])" $Matches[2] }
}

if (Test-Path $Out) { Remove-Item $Out -Recurse -Force -Confirm:$false }
$work = "$Out\work"
$pack = "$Out\package"
New-Item -ItemType Directory -Force $work, $pack | Out-Null

Invoke-Tool cl @(
    '/nologo', '/std:c++20', '/O2', '/GS', '/W4', '/WX', '/wd4324', '/EHsc', '/MT', '/guard:cf', '/DUNICODE', '/D_UNICODE',
    '/D_WIN64', '/D_AMD64_', '/DAMD64', '/DWINVER=0x0A00', '/D_WIN32_WINNT=0x0A00', '/DUMDF_DRIVER',
    "/DUMDF_VERSION_MAJOR=2", "/DUMDF_VERSION_MINOR=$($umdf.Split('.')[1])",
    '/DIDDCX_VERSION_MAJOR=1', '/DIDDCX_VERSION_MINOR=6', '/DIDDCX_MINIMUM_VERSION_REQUIRED=4',
    "/external:I$kit\Include\wdf\umdf\$umdf", "/external:I$kit\Include\$sdk\um\iddcx\1.6", "/external:I$kit\Include\$sdk\um",
    "/external:I$kit\Include\$sdk\shared", '/external:W0', "/Fo$work\driver.obj", "$PSScriptRoot\driver.cpp",
    '/link', '/DLL', '/NOLOGO', '/guard:cf', "/OUT:$pack\FeresaScreen.dll", "/IMPLIB:$work\FeresaScreen.lib", '/PDBALTPATH:%_PDB%',
    "/LIBPATH:$kit\Lib\wdf\umdf\x64\$umdf", "/LIBPATH:$kit\Lib\$sdk\um\x64\iddcx\1.6", "/LIBPATH:$kit\Lib\$sdk\um\x64",
    'WdfDriverStubUm.lib', 'iddcxstub.lib', 'OneCoreUAP.lib', 'avrt.lib', 'd3d11.lib', 'dxgi.lib', 'ntdll.lib', 'advapi32.lib'
)

Copy-Item "$PSScriptRoot\FeresaScreen.inf" $pack
$inf = "$pack\FeresaScreen.inf"
Invoke-Tool "$kit\bin\$sdk\x64\stampinf.exe" @('-f', $inf, '-d', '*', '-v', $Version, '-a', 'amd64', '-u', "$umdf.0", '-n')
Invoke-Tool "$kit\tools\$sdk\x64\infverif.exe" @('/w', '/v', $inf)
Invoke-Tool "$kit\bin\$sdk\x86\Inf2Cat.exe" @("/driver:$pack", '/os:10_NI_X64,10_GE_X64', '/uselocaltime')

$cert = New-SelfSignedCertificate -Type Custom -Subject 'CN=Feresa screen driver' -KeyAlgorithm RSA -KeyLength 3072 `
    -HashAlgorithm SHA256 -KeyUsage DigitalSignature -KeyExportPolicy NonExportable -NotAfter (Get-Date).AddYears(10) `
    -TextExtension '2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}ca=false' -CertStoreLocation Cert:\CurrentUser\My
try {
    $signtool = "${env:ProgramFiles(x86)}\Windows Kits\10\bin\$sdk\x64\signtool.exe"
    foreach ($file in "$pack\FeresaScreen.dll") { Invoke-Tool $signtool @('sign', '/q', '/fd', 'SHA256', '/sha1', $cert.Thumbprint, $file) }
    # The catalog holds the hash of the signed file.
    Remove-Item "$pack\FeresaScreen.cat" -Confirm:$false
    Invoke-Tool "$kit\bin\$sdk\x86\Inf2Cat.exe" @("/driver:$pack", '/os:10_NI_X64,10_GE_X64', '/uselocaltime')
    Invoke-Tool $signtool @('sign', '/q', '/fd', 'SHA256', '/sha1', $cert.Thumbprint, "$pack\FeresaScreen.cat")
    Export-Certificate -Cert $cert -FilePath "$pack\FeresaScreen.cer" | Out-Null
} finally {
    Remove-Item "Cert:\CurrentUser\My\$($cert.Thumbprint)" -DeleteKey -Confirm:$false
}
Get-ChildItem $pack | Select-Object Name, Length
