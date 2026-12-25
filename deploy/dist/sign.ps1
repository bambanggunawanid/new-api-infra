# Signs one Windows program:  pwsh deploy/dist/sign.ps1 <file>
# The certificate comes from WINDOWS_CERTIFICATE (a .pfx file in base64) and WINDOWS_CERTIFICATE_PASSWORD. Prints "signed"
# or, when there is no certificate, "unsigned" and a note for the run.
param([Parameter(Mandatory)][string]$File)
$ErrorActionPreference = 'Stop'

if (-not $env:WINDOWS_CERTIFICATE) {
    Write-Host "::notice::Windows: no certificate, so $(Split-Path -Leaf $File) is not signed. Windows warns before its first start when it was loaded with the browser."
    return 'unsigned'
}
$pfx = Join-Path ([IO.Path]::GetTempPath()) 'sign.pfx'
try {
    [IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:WINDOWS_CERTIFICATE))
    $password = ConvertTo-SecureString $env:WINDOWS_CERTIFICATE_PASSWORD -AsPlainText -Force
    $certificate = Get-PfxCertificate -FilePath $pfx -Password $password
    # The time stamp keeps the signature valid after the certificate has ended.
    $result = Set-AuthenticodeSignature $File -Certificate $certificate -HashAlgorithm SHA256 -TimestampServer 'http://timestamp.digicert.com'
    if ($result.Status -ne 'Valid') { throw "The signature was refused: $($result.StatusMessage)" }
}
finally { Remove-Item -Force -ErrorAction SilentlyContinue $pfx }
return 'signed'
