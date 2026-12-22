<#
D2.8a Windows Sandbox guest runner. Reviewable source: it is NOT run on the host, only parse-checked.

Launched inside the Sandbox by the .wsb LogonCommand:
  powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:\stage\guest-run.ps1
It takes no arguments. Everything it needs is in C:\stage\guest-config.json, which is part of the
read-only staged folder and whose digest the host recorded in its own manifest before launch.

Scope: it reads C:\stage, writes only these files to C:\export, runs the staged harness once and then
shuts the guest down. Nothing is installed, downloaded or sent anywhere (the guest has no network).
  done.json  probe.json  scene-report.json  netlog.json  guest-run.log
Values of environment variables are never read into any output, only their names.
Keep this file ASCII: Windows PowerShell 5.1 reads a file without a byte order mark as ANSI.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Stage = 'C:\stage'
$Export = 'C:\export'
$MaxHoldSeconds = 60
$RunTimeoutSeconds = 300
$ConnectTimeoutMs = 3000
$MaxLogTailBytes = 200000
$MaxSceneReportBytes = 4194304
$MaxNetlogBytes = 33554432
$ConfigSchema = 'apollo-review-guest-config/1'
$DoneSchema = 'apollo-review-guest-done/1'
$ProbeSchema = 'apollo-review-guest-probe/1'
# Same list as PASS_THROUGH in scripts/review_host.py: the only names the harness inherits.
$PassThrough = @(
    'SystemRoot', 'windir', 'SystemDrive', 'ComSpec', 'PATHEXT', 'ProgramData', 'ProgramFiles',
    'ProgramFiles(x86)', 'ProgramW6432', 'CommonProgramFiles', 'CommonProgramFiles(x86)',
    'CommonProgramW6432', 'ALLUSERSPROFILE', 'PUBLIC', 'NUMBER_OF_PROCESSORS',
    'PROCESSOR_ARCHITECTURE', 'OS'
)
# Same list as DECOY_COMMANDS in scripts/review_host.py.
$DecoyCommands = @('claude', 'codex', 'gemini', 'agy', 'antigravity')
$ProviderDirs = @('.claude', '.codex', '.gemini', '.agy', '.antigravity', '.anthropic', '.openai', '.config\gh')
$Utf8 = New-Object System.Text.UTF8Encoding($false)
$LogPath = Join-Path $Export 'guest-run.log'

$LoopbackTlsSource = @'
using System;
using System.Net;
using System.Net.Security;
using System.Net.Sockets;
using System.Security.Authentication;
using System.Security.Cryptography;
using System.Security.Cryptography.X509Certificates;
using System.Threading.Tasks;

public static class ReviewLoopbackTls
{
    // One TLS 1.2 handshake and one echoed byte between two sockets on guest loopback.
    public static string Run()
    {
        using (RSACryptoServiceProvider rsa = new RSACryptoServiceProvider(2048))
        {
            CertificateRequest request = new CertificateRequest("CN=localhost", rsa, HashAlgorithmName.SHA256, RSASignaturePadding.Pkcs1);
            X509Certificate2 ephemeral = request.CreateSelfSigned(DateTimeOffset.UtcNow.AddMinutes(-5), DateTimeOffset.UtcNow.AddHours(1));
            X509Certificate2 cert = new X509Certificate2(ephemeral.Export(X509ContentType.Pfx, "t"), "t");
            TcpListener listener = new TcpListener(IPAddress.Loopback, 0);
            listener.Start();
            try
            {
                int port = ((IPEndPoint)listener.LocalEndpoint).Port;
                Task<string> server = Task.Run(() =>
                {
                    using (TcpClient accepted = listener.AcceptTcpClient())
                    using (SslStream ssl = new SslStream(accepted.GetStream(), false))
                    {
                        ssl.AuthenticateAsServer(cert, false, SslProtocols.Tls12, false);
                        int b = ssl.ReadByte();
                        ssl.WriteByte((byte)b);
                        ssl.Flush();
                        return ssl.SslProtocol.ToString();
                    }
                });
                using (TcpClient client = new TcpClient())
                {
                    client.ReceiveTimeout = 10000;
                    client.SendTimeout = 10000;
                    client.Connect(IPAddress.Loopback, port);
                    using (SslStream ssl = new SslStream(client.GetStream(), false, (s, c, ch, e) => true))
                    {
                        ssl.AuthenticateAsClient("localhost", null, SslProtocols.Tls12, false);
                        ssl.WriteByte(42);
                        ssl.Flush();
                        if (ssl.ReadByte() != 42) { throw new InvalidOperationException("echo mismatch"); }
                        if (!server.Wait(10000)) { throw new TimeoutException("server side did not finish"); }
                        return ssl.SslProtocol.ToString();
                    }
                }
            }
            finally
            {
                listener.Stop();
            }
        }
    }
}
'@

function Write-Log([string]$Message) {
    $line = '{0} {1}' -f (Get-Date).ToUniversalTime().ToString('o'), $Message
    [System.IO.File]::AppendAllText($LogPath, $line + "`r`n", $Utf8)
}

function Write-Json([string]$Name, $Value) {
    $text = ConvertTo-Json -InputObject $Value -Depth 8
    [System.IO.File]::WriteAllText((Join-Path $Export $Name), $text, $Utf8)
}

function Get-StageDigests {
    $map = [ordered]@{}
    foreach ($item in (Get-ChildItem -LiteralPath $Stage -Force | Sort-Object Name)) {
        if ($item.PSIsContainer) { throw ('stage holds a directory: ' + $item.Name) }
        $map[$item.Name] = (Get-FileHash -LiteralPath $item.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    return $map
}

function Test-TcpConnect([string]$Target) {
    $address = $Target.Substring(0, $Target.LastIndexOf(':'))
    $port = [int]$Target.Substring($Target.LastIndexOf(':') + 1)
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $task = $client.ConnectAsync($address, $port)
        return ($task.Wait($ConnectTimeoutMs) -and $client.Connected)
    }
    catch { return $false }
    finally { $client.Dispose() }
}

function Get-WebView2 {
    $version = ''
    try {
        $key = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
        $version = [string](Get-ItemProperty -LiteralPath $key -ErrorAction Stop).pv
    }
    catch { $version = '' }
    $present = $false
    if ($version -ne '') {
        $exe = Join-Path ${env:ProgramFiles(x86)} ('Microsoft\EdgeWebView\Application\' + $version + '\msedgewebview2.exe')
        $present = Test-Path -LiteralPath $exe -PathType Leaf
    }
    return [ordered]@{ version = $version; exe_present = [bool]$present }
}

$started = Get-Date
$work = Join-Path $env:LOCALAPPDATA 'apollo-review'
try {
    New-Item -ItemType Directory -Force -Path $Export | Out-Null
    Write-Log 'guest runner started'

    $config = [System.IO.File]::ReadAllText((Join-Path $Stage 'guest-config.json'), $Utf8) | ConvertFrom-Json
    if ($config.schema -ne $ConfigSchema) { throw 'unexpected guest-config schema' }
    $nonce = [string]$config.nonce
    $hold = $null
    if ($null -ne $config.hold_seconds) {
        $hold = [int]$config.hold_seconds
        if ($hold -lt 1 -or $hold -gt $MaxHoldSeconds) { throw ('hold outside 1..' + $MaxHoldSeconds) }
    }
    $harness = Join-Path $Stage ([string]$config.harness_name)

    $before = Get-StageDigests
    if ($before[[string]$config.harness_name] -ne [string]$config.harness_sha256) { throw 'staged harness digest differs from the config' }
    Write-Log 'staged digests verified'

    # --- Guest-side probes (independent of the host canaries) -------------------------------------
    $absentChecked = [string[]]@($config.absent_paths)
    $absentPresent = [string[]]@($absentChecked | Where-Object { Test-Path -LiteralPath $_ -ErrorAction SilentlyContinue })
    $commands = [string[]]@($DecoyCommands | Where-Object { Get-Command $_ -ErrorAction SilentlyContinue })
    $dirs = [System.Collections.Generic.List[string]]::new()
    foreach ($relative in $ProviderDirs) {
        if (Test-Path -LiteralPath (Join-Path $env:USERPROFILE $relative)) { $dirs.Add($relative) }
    }
    # A failed enumeration is recorded as such: an empty list alone must never read as "no address".
    $addresses = [string[]]@()
    $addressesEnumerated = $false
    try {
        $found = @(Get-NetIPAddress -ErrorAction Stop)
        $addresses = [string[]]@($found | Where-Object { $_.IPAddress -ne '127.0.0.1' -and $_.IPAddress -ne '::1' } | ForEach-Object { [string]$_.IPAddress })
        $addressesEnumerated = $true
    }
    catch {
        $addresses = [string[]]@()
        Write-Log ('address enumeration failed: ' + $_.Exception.GetType().Name)
    }
    $external = @([ordered]@{ target = [string]$config.external_target; connected = [bool](Test-TcpConnect ([string]$config.external_target)) })
    $canaries = @()
    foreach ($target in @($config.host_canaries)) {
        $canaries += [ordered]@{ target = [string]$target; connected = [bool](Test-TcpConnect ([string]$target)) }
    }
    $tlsOk = $false
    $tlsProtocol = ''
    try {
        Add-Type -TypeDefinition $LoopbackTlsSource -ReferencedAssemblies 'System.dll', 'System.Core.dll'
        $tlsProtocol = [string][ReviewLoopbackTls]::Run()
        $tlsOk = $true
    }
    catch { Write-Log ('loopback TLS probe failed: ' + $_.Exception.Message) }

    $probe = [ordered]@{
        schema = $ProbeSchema
        nonce = $nonce
        user = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
        users_dirs = [string[]]@(Get-ChildItem -LiteralPath 'C:\Users' -Force | ForEach-Object { $_.Name })
        drive_letters = [string[]]@([System.IO.DriveInfo]::GetDrives() | ForEach-Object { $_.Name.Substring(0, 1).ToUpperInvariant() })
        absent_paths_checked = $absentChecked
        absent_paths_present = $absentPresent
        provider_commands_resolved = $commands
        provider_dirs_present = [string[]]@($dirs)
        addresses_enumerated = [bool]$addressesEnumerated
        non_loopback_addresses = $addresses
        external_connects = [object[]]$external
        host_canary_connects = [object[]]$canaries
        loopback_tls = [ordered]@{ handshake = $tlsOk; protocol = $tlsProtocol }
        environment_names = [string[]]@([System.Environment]::GetEnvironmentVariables().Keys | ForEach-Object { [string]$_ } | Sort-Object)
    }
    Write-Json 'probe.json' $probe
    Write-Log 'probes written'

    # --- The harness, in an environment built from nothing ----------------------------------------
    $inherited = @{}
    foreach ($name in $PassThrough) {
        $value = [System.Environment]::GetEnvironmentVariable($name)
        if ($null -ne $value) { $inherited[$name] = $value }
    }
    $system = [string]$inherited['SystemRoot']
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
    $tmp = Join-Path $work 'tmp'
    $homeDir = Join-Path $work 'home'
    $bin = Join-Path $work 'decoy-bin'
    $markers = Join-Path $work 'markers'
    foreach ($folder in @($tmp, $bin, $markers, (Join-Path $homeDir 'AppData\Roaming'), (Join-Path $homeDir 'AppData\Local'))) {
        New-Item -ItemType Directory -Force -Path $folder | Out-Null
    }
    foreach ($name in $DecoyCommands) {
        [System.IO.File]::WriteAllText((Join-Path $bin ($name + '.cmd')), ('@echo invoked> "' + (Join-Path $markers ($name + '.marker')) + '"' + "`r`n"), [System.Text.Encoding]::ASCII)
    }
    foreach ($sub in @('Roaming', 'Local')) {
        $decoy = Join-Path $homeDir ('AppData\' + $sub + '\Apollo\decoy-profile')
        New-Item -ItemType Directory -Force -Path $decoy | Out-Null
        [System.IO.File]::WriteAllText((Join-Path $decoy 'decoy.marker'), "benign decoy of a real profile folder`r`n", [System.Text.Encoding]::ASCII)
    }
    $report = Join-Path $work 'scene-report.json'
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = Join-Path $system 'System32\cmd.exe'
    $log = Join-Path $work 'harness.log'
    $psi.Arguments = '/c ""' + $harness + '" > "' + $log + '" 2>&1"'
    $psi.WorkingDirectory = $work
    $psi.UseShellExecute = $false
    $psi.EnvironmentVariables.Clear()
    foreach ($name in $inherited.Keys) { $psi.EnvironmentVariables[$name] = $inherited[$name] }
    $psi.EnvironmentVariables['TEMP'] = $tmp
    $psi.EnvironmentVariables['TMP'] = $tmp
    $psi.EnvironmentVariables['USERPROFILE'] = $homeDir
    $psi.EnvironmentVariables['HOME'] = $homeDir
    $psi.EnvironmentVariables['APPDATA'] = Join-Path $homeDir 'AppData\Roaming'
    $psi.EnvironmentVariables['LOCALAPPDATA'] = Join-Path $homeDir 'AppData\Local'
    $psi.EnvironmentVariables['PATH'] = ($bin + ';' + (Join-Path $system 'System32') + ';' + $system)
    $psi.EnvironmentVariables['APOLLO_REVIEW_REPORT'] = $report
    $psi.EnvironmentVariables['APOLLO_REVIEW_NONCE'] = $nonce
    $psi.EnvironmentVariables['APOLLO_REVIEW_SANDBOX'] = $work
    if ($null -ne $hold) { $psi.EnvironmentVariables['APOLLO_REVIEW_HOLD'] = [string]$hold }

    $runStarted = Get-Date
    $proc = [System.Diagnostics.Process]::Start($psi)
    $limit = $RunTimeoutSeconds
    if ($null -ne $hold) { $limit += $hold }
    $timedOut = $false
    if (-not $proc.WaitForExit($limit * 1000)) {
        $timedOut = $true
        & (Join-Path $system 'System32\taskkill.exe') /PID $proc.Id /T /F | Out-Null
        $proc.WaitForExit(10000) | Out-Null
    }
    $exitCode = -1
    if (-not $timedOut) { $exitCode = [int]$proc.ExitCode }
    $seconds = [math]::Round(((Get-Date) - $runStarted).TotalSeconds, 1)
    Write-Log ('harness exit ' + $exitCode + ' timed_out ' + $timedOut + ' seconds ' + $seconds)

    if (Test-Path -LiteralPath $log) {
        $bytes = [System.IO.File]::ReadAllBytes($log)
        $skip = [math]::Max(0, $bytes.Length - $MaxLogTailBytes)
        Write-Log ('harness output, last ' + ($bytes.Length - $skip) + ' bytes follow')
        [System.IO.File]::AppendAllText($LogPath, $Utf8.GetString($bytes, $skip, $bytes.Length - $skip) + "`r`n", $Utf8)
    }
    $markerFiles = @(Get-ChildItem -LiteralPath $markers -File -ErrorAction SilentlyContinue)
    Write-Log ('decoy provider markers: ' + $markerFiles.Count)

    # --- Export: only the allowed names, each bounded ---------------------------------------------
    if ((Test-Path -LiteralPath $report) -and ((Get-Item -LiteralPath $report).Length -le $MaxSceneReportBytes)) {
        Copy-Item -LiteralPath $report -Destination (Join-Path $Export 'scene-report.json') -Force
    }
    else { Write-Log 'scene report missing or too large' }
    $netlogs = @(Get-ChildItem -LiteralPath $work -Recurse -Filter 'review-netlog.json' -File -ErrorAction SilentlyContinue)
    if ($netlogs.Count -eq 1 -and $netlogs[0].Length -le $MaxNetlogBytes) {
        Copy-Item -LiteralPath $netlogs[0].FullName -Destination (Join-Path $Export 'netlog.json') -Force
    }
    else { Write-Log ('netlog not exported (found ' + $netlogs.Count + ')') }

    $after = Get-StageDigests
    $webview2 = Get-WebView2
    $name = [string]$config.harness_name
    Write-Json 'done.json' ([ordered]@{
        schema = $DoneSchema
        nonce = $nonce
        harness_sha256_before = [string]$before[$name]
        harness_sha256_after = [string]$after[$name]
        stage_before = $before
        stage_after = $after
        harness_exit = $exitCode
        timed_out = $timedOut
        seconds = [math]::Round(((Get-Date) - $started).TotalSeconds, 1)
        hold_seconds = $hold
        webview2 = $webview2
    })
    Write-Log 'done'
}
catch {
    try { Write-Log ('FATAL: ' + $_.Exception.Message) } catch { }
}
finally {
    # The guest closes its own Sandbox instance. No host-side termination is part of the normal path.
    try { Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\shutdown.exe') -ArgumentList '/s', '/t', '5' -WindowStyle Hidden } catch { }
}
