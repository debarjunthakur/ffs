# Installs the latest ffs, or updates it:
#   irm https://raw.githubusercontent.com/debarjunthakur/ffs/main/install.ps1 | iex

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $release = 'https://github.com/debarjunthakur/ffs/releases/latest/download'
    $folder = Join-Path ([IO.Path]::GetTempPath()) "ffs-$([guid]::NewGuid())"
    [void](New-Item -ItemType Directory $folder)
    try {
        Invoke-WebRequest "$release/SHA256SUMS" -OutFile "$folder\SHA256SUMS" -UseBasicParsing
        $line = Get-Content "$folder\SHA256SUMS" | Where-Object { $_ -match '-windows-x64-setup\.exe$' } | Select-Object -First 1
        if (-not $line) { throw 'The latest release has no installer for Windows.' }
        $sum, $name = $line -split '\s+\*?', 2
        Write-Host "Downloading $name"
        $setup = Join-Path $folder $name
        Invoke-WebRequest "$release/$name" -OutFile $setup -UseBasicParsing
        if ((Get-FileHash $setup -Algorithm SHA256).Hash -ne $sum) { throw 'The download is damaged, nothing was installed.' }
        Write-Host 'Installing. Open ffs windows close.'
        $done = Start-Process $setup -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -Wait -PassThru
        if ($done.ExitCode) { throw "The installer failed with code $($done.ExitCode)." }
        Write-Host 'ffs is in the start menu. New terminals know the command ffs.'
    }
    finally {
        Remove-Item -Recurse -Force $folder -ErrorAction SilentlyContinue
    }
}
