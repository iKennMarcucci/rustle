& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    $page = 'https://github.com/iKennMarcucci/rustle/releases'
    $feed = 'https://api.github.com/repos/iKennMarcucci/rustle/releases?per_page=100'
    $pin = '9e58a450856c7aa2ea5099bdf171bbb2b0161c558ff392d190fd5f182056ad11'
    $architecture = 'AMD64'
    $build = 26100
    $mutex = 'Local\io.github.ikennmarcucci.Rustle'

    function Get-Text([string] $english, [string] $spanish, [string] $value) {
        $text = if ($PSUICulture -like 'es*') { [regex]::Unescape($spanish) } else { $english }
        $text -f $value
    }

    function Stop-Install([string] $english, [string] $spanish, [string] $value) {
        throw 'rustle-install: ' + (Get-Text $english $spanish $value)
    }

    function Get-Hash([byte[]] $bytes) {
        $sha = [Security.Cryptography.SHA256]::Create()
        try { [BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant() }
        finally { $sha.Dispose() }
    }

    function Test-Signature([byte[]] $content, [byte[]] $signature) {
        $library = if ($PSVersionTable.PSEdition -eq 'Core') { 'System.Security.Cryptography.Pkcs' } else { 'System.Security' }
        Add-Type -AssemblyName $library
        try {
            $signed = [Security.Cryptography.Pkcs.ContentInfo]::new($content)
            $message = [Security.Cryptography.Pkcs.SignedCms]::new($signed, $true)
            $message.Decode($signature)
            $message.CheckSignature($true)
            $message.SignerInfos.Count -eq 1 -and (Get-Hash $message.SignerInfos[0].Certificate.RawData) -eq $pin
        }
        catch { $false }
    }

    function Test-Running {
        $open = $null
        try { [Threading.Mutex]::TryOpenExisting($mutex, [ref] $open) }
        catch [UnauthorizedAccessException] { $true }
        finally { if ($open) { $open.Dispose() } }
    }

    function Find-Release($releases, [string] $version) {
        $found = $null
        foreach ($release in $releases) {
            $tag = [string] $release.tag_name
            if ($release.draft -or $tag -cnotmatch '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$') { continue }
            $name = "Rustle-$($tag.Substring(1))-windows-x64-setup.exe"
            $names = @($release.assets | ForEach-Object { $_.name })
            if ($names -cnotcontains $name -or $names -cnotcontains "$name.p7s") { continue }
            $entry = [pscustomobject] @{
                Tag = $tag
                Name = $name
                Digest = [string] ($release.assets | Where-Object { $_.name -ceq $name } | Select-Object -First 1).digest
                Preview = $tag.Contains('-') -or $release.prerelease
            }
            if ($version) {
                if ($tag -ceq $version) { return $entry }
            }
            elseif ($entry.Preview) {
                if (-not $found) { $found = $entry }
            }
            elseif (-not $found -or $found.Preview -or [version] $tag.Substring(1) -gt [version] $found.Tag.Substring(1)) {
                $found = $entry
            }
        }
        if (-not $version) { $found }
    }

    if ($ExecutionContext.SessionState.LanguageMode -ne 'FullLanguage') {
        Stop-Install 'This PC limits what PowerShell may do, so this command cannot check the download. The installer is at {0}' 'Este PC limita lo que puede hacer PowerShell, as\u00ed que este comando no puede comprobar la descarga. El instalador est\u00e1 en {0}' $page
    }
    if ([Environment]::OSVersion.Platform -ne 'Win32NT' -or [Environment]::OSVersion.Version.Build -lt $build) {
        Stop-Install 'Rustle needs Windows 11 version 24H2 or later.' 'Rustle necesita Windows 11 versi\u00f3n 24H2 o posterior.'
    }
    $machine = (Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager\Environment').PROCESSOR_ARCHITECTURE
    if ($machine -ne $architecture) {
        Stop-Install 'Rustle needs a PC with an x64 processor.' 'Rustle necesita un PC con procesador x64.'
    }
    if (Test-Running) {
        Stop-Install 'Rustle is open. Close it and run this command in another terminal, such as Windows PowerShell. Nothing was installed.' 'Rustle est\u00e1 abierto. Ci\u00e9rralo y ejecuta este comando en otra terminal, como Windows PowerShell. No se ha instalado nada.'
    }

    $downloads = "$page/download"
    if ($env:RUSTLE_UPDATE_FEED) {
        $feed = $env:RUSTLE_UPDATE_FEED
        if ($feed -notmatch '^(https://|http://(127\.0\.0\.1|localhost):)[^?#]*/') {
            Stop-Install 'RUSTLE_UPDATE_FEED must be an https address.' 'RUSTLE_UPDATE_FEED debe ser una direcci\u00f3n https.'
        }
        $downloads = $Matches[0].TrimEnd('/')
    }
    $version = $env:RUSTLE_VERSION
    if ($version -and $version -notlike 'v*') { $version = "v$version" }

    try { $releases = Invoke-RestMethod -UseBasicParsing -Uri $feed }
    catch { Stop-Install 'Could not read the list of releases: {0}' 'No se pudo leer la lista de versiones: {0}' $_.Exception.Message }
    $release = Find-Release $releases $version
    if (-not $release -and $version) {
        Stop-Install 'There is no Rustle {0} for Windows.' 'No hay Rustle {0} para Windows.' $version
    }
    if (-not $release) {
        Stop-Install 'None of the published versions of Rustle is for Windows. See {0}' 'Ninguna de las versiones publicadas de Rustle es para Windows. Consulta {0}' $page
    }
    if ($release.Preview -and -not $version) {
        Stop-Install 'There is no stable version of Rustle for Windows yet. To install the preview, run this first: $env:RUSTLE_VERSION = ''{0}''' 'Todav\u00eda no hay una versi\u00f3n estable de Rustle para Windows. Para instalar la preliminar, ejecuta antes: $env:RUSTLE_VERSION = ''{0}''' $release.Tag
    }

    $folder = Join-Path ([IO.Path]::GetTempPath()) "rustle-install-$([guid]::NewGuid())"
    $setup = Join-Path $folder $release.Name
    $null = New-Item -ItemType Directory -Path $folder
    try {
        Write-Host (Get-Text 'Downloading Rustle {0}' 'Descargando Rustle {0}' $release.Tag)
        try {
            foreach ($name in $release.Name, "$($release.Name).p7s") {
                Invoke-WebRequest -UseBasicParsing -Uri "$downloads/$($release.Tag)/$name" -OutFile (Join-Path $folder $name)
            }
        }
        catch { Stop-Install 'Could not download Rustle: {0}' 'No se pudo descargar Rustle: {0}' $_.Exception.Message }
        $content = [IO.File]::ReadAllBytes($setup)
        if ($release.Digest -and $release.Digest -ne "sha256:$(Get-Hash $content)") {
            Stop-Install 'The download is damaged: its checksum does not match. Nothing was installed.' 'La descarga est\u00e1 da\u00f1ada: su checksum no coincide. No se ha instalado nada.'
        }
        if (-not (Test-Signature $content ([IO.File]::ReadAllBytes("$setup.p7s")))) {
            Stop-Install 'The download is not signed with the certificate of Rustle. Nothing was installed.' 'La descarga no est\u00e1 firmada con el certificado de Rustle. No se ha instalado nada.'
        }
        try { $process = Start-Process -FilePath $setup -ArgumentList '/VERYSILENT', '/NORESTART' -Wait -PassThru }
        catch { Stop-Install 'Windows did not start the installer: {0}' 'Windows no ha iniciado el instalador: {0}' $_.Exception.Message }
        if ($process.ExitCode -ne 0) {
            Stop-Install 'The installer stopped with code {0}. Rustle was not installed.' 'El instalador termin\u00f3 con el c\u00f3digo {0}. Rustle no se ha instalado.' $process.ExitCode
        }
        Write-Host (Get-Text 'Rustle {0} is installed. Open it from the Start menu.' 'Rustle {0} est\u00e1 instalado. \u00c1brelo desde el men\u00fa Inicio.' $release.Tag)
    }
    finally { Remove-Item -LiteralPath $folder -Recurse -Force -ErrorAction SilentlyContinue }
}
