#Requires -Version 5.1
<#
.SYNOPSIS
  D1.3a.2: observe a staged release apollo-desktop.exe on its sibling data/ profile.

  The release window accepts no script from outside: it refuses the WebView2 debugging and
  browser-argument overrides. This script therefore drives the production UI through UI Automation
  and the native pickers, and observes the process tree from outside:

  - the approved IPC path: attach, folder pick and note pick register a project the CLI then reads;
  - the effective WebView2 browser command line, Runtime version and user data folder;
  - TCP and UDP endpoints of every process the Desktop starts, sampled during the whole session,
    with a positive control on a local fixture owned by this script;
  - the window text, which must not contain the runner bearer, CA or port;
  - refusal of a debugging-port override, with no window and no listening port.

  Writes a JSON summary to -OutFile. Stops only processes that this script started, by ID.
#>
param(
    [Parameter(Mandatory = $true)] [string] $Session,
    [Parameter(Mandatory = $true)] [string] $OutFile,
    [int] $TimeoutSeconds = 60
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Net;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class ReleaseProbe {
  // ---- process tree -------------------------------------------------------------------------
  [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
  struct PROCESSENTRY32 {
    public uint dwSize, cntUsage, th32ProcessID; public IntPtr th32DefaultHeapID;
    public uint th32ModuleID, cntThreads, th32ParentProcessID; public int pcPriClassBase; public uint dwFlags;
    [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)] public string szExeFile;
  }
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateToolhelp32Snapshot(uint flags, uint pid);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32FirstW(IntPtr snap, ref PROCESSENTRY32 e);
  [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern bool Process32NextW(IntPtr snap, ref PROCESSENTRY32 e);
  [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);

  /// Every live process whose parent chain reaches `root`, with `root`, as pid -> image name.
  public static Dictionary<int, string> Tree(int root) {
    var parent = new Dictionary<int, int>(); var name = new Dictionary<int, string>();
    IntPtr snap = CreateToolhelp32Snapshot(2, 0);
    var e = new PROCESSENTRY32(); e.dwSize = (uint)Marshal.SizeOf(typeof(PROCESSENTRY32));
    if (Process32FirstW(snap, ref e)) do {
      parent[(int)e.th32ProcessID] = (int)e.th32ParentProcessID; name[(int)e.th32ProcessID] = e.szExeFile;
    } while (Process32NextW(snap, ref e));
    CloseHandle(snap);
    var result = new Dictionary<int, string>();
    foreach (var pid in parent.Keys) {
      int p = pid; int guard = 0;
      while (guard++ < 64) {
        if (p == root) { result[pid] = name[pid]; break; }
        int next; if (!parent.TryGetValue(p, out next) || next == p || next == 0) break; p = next;
      }
    }
    return result;
  }

  // ---- endpoint tables ----------------------------------------------------------------------
  [DllImport("iphlpapi.dll")] static extern uint GetExtendedTcpTable(IntPtr t, ref int size, bool order, int af, int cls, int r);
  [DllImport("iphlpapi.dll")] static extern uint GetExtendedUdpTable(IntPtr t, ref int size, bool order, int af, int cls, int r);
  const int AF_INET = 2, AF_INET6 = 23, TCP_OWNER_PID_ALL = 5, UDP_OWNER_PID = 1;

  static IntPtr Table(bool tcp, int af, out int rows) {
    int size = 0;
    if (tcp) GetExtendedTcpTable(IntPtr.Zero, ref size, false, af, TCP_OWNER_PID_ALL, 0);
    else GetExtendedUdpTable(IntPtr.Zero, ref size, false, af, UDP_OWNER_PID, 0);
    for (int attempt = 0; attempt < 4; attempt++) {
      size += 4096; IntPtr buf = Marshal.AllocHGlobal(size);
      uint rc = tcp ? GetExtendedTcpTable(buf, ref size, false, af, TCP_OWNER_PID_ALL, 0)
                    : GetExtendedUdpTable(buf, ref size, false, af, UDP_OWNER_PID, 0);
      if (rc == 0) { rows = Marshal.ReadInt32(buf); return buf; }
      Marshal.FreeHGlobal(buf);
    }
    rows = 0; return IntPtr.Zero;
  }

  static int Port(IntPtr p) { return (Marshal.ReadByte(p) << 8) | Marshal.ReadByte(p, 1); }
  static string V4(IntPtr p) { return new IPAddress(BitConverter.GetBytes(Marshal.ReadInt32(p))).ToString(); }
  static string V6(IntPtr p) { var b = new byte[16]; Marshal.Copy(p, b, 0, 16); return "[" + new IPAddress(b) + "]"; }
  static readonly string[] States = { "", "CLOSED", "LISTEN", "SYN_SENT", "SYN_RCVD", "ESTABLISHED", "FIN_WAIT1",
    "FIN_WAIT2", "CLOSE_WAIT", "CLOSING", "LAST_ACK", "TIME_WAIT", "DELETE_TCB" };

  /// One line per endpoint owned by a process in `pids`: "proto pid local remote state".
  public static List<string> Endpoints(ICollection<int> pids) {
    var rows = new List<string>();
    foreach (int af in new[] { AF_INET, AF_INET6 }) {
      int n; IntPtr t = Table(true, af, out n);
      int stride = af == AF_INET ? 24 : 56;
      for (int i = 0; i < n && t != IntPtr.Zero; i++) {
        IntPtr r = t + 4 + i * stride;
        string local, remote; int state, pid;
        if (af == AF_INET) {
          state = Marshal.ReadInt32(r); local = V4(r + 4) + ":" + Port(r + 8);
          remote = V4(r + 12) + ":" + Port(r + 16); pid = Marshal.ReadInt32(r + 20);
        } else {
          local = V6(r) + ":" + Port(r + 20); remote = V6(r + 24) + ":" + Port(r + 44);
          state = Marshal.ReadInt32(r + 48); pid = Marshal.ReadInt32(r + 52);
        }
        if (pids.Contains(pid)) rows.Add("tcp " + pid + " " + local + " " + remote + " " + (state < States.Length ? States[state] : state.ToString()));
      }
      if (t != IntPtr.Zero) Marshal.FreeHGlobal(t);
      t = Table(false, af, out n);
      stride = af == AF_INET ? 12 : 28;
      for (int i = 0; i < n && t != IntPtr.Zero; i++) {
        IntPtr r = t + 4 + i * stride;
        string local; int pid;
        if (af == AF_INET) { local = V4(r) + ":" + Port(r + 4); pid = Marshal.ReadInt32(r + 8); }
        else { local = V6(r) + ":" + Port(r + 20); pid = Marshal.ReadInt32(r + 24); }
        if (pids.Contains(pid)) rows.Add("udp " + pid + " " + local);
      }
      if (t != IntPtr.Zero) Marshal.FreeHGlobal(t);
    }
    return rows;
  }

  // ---- sampler ------------------------------------------------------------------------------
  static Thread sampler; static volatile bool running;
  public static readonly HashSet<string> Seen = new HashSet<string>();
  public static readonly Dictionary<int, string> Members = new Dictionary<int, string>();
  public static int Samples;

  /// Samples the endpoints of `root`'s process tree, plus `extra`, every `ms` milliseconds.
  public static void Start(int root, int extra, int ms) {
    running = true;
    sampler = new Thread(() => {
      while (running) {
        var tree = Tree(root); if (extra != 0) tree[extra] = "control";
        var rows = Endpoints(tree.Keys);
        lock (Seen) { foreach (var kv in tree) Members[kv.Key] = kv.Value; foreach (var r in rows) Seen.Add(r); Samples++; }
        Thread.Sleep(ms);
      }
    });
    sampler.IsBackground = true; sampler.Start();
  }
  public static void Stop() { running = false; if (sampler != null) sampler.Join(5000); }

  // ---- native dialogs -----------------------------------------------------------------------
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr p, EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out int pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern int GetDlgCtrlID(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
  [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);

  static string Class(IntPtr h) { var s = new StringBuilder(256); GetClassNameW(h, s, 256); return s.ToString(); }

  static IntPtr Control(IntPtr dialog, string cls, int[] ids) {
    IntPtr found = IntPtr.Zero;
    EnumChildWindows(dialog, (h, l) => {
      if (found == IntPtr.Zero && Class(h) == cls && Array.IndexOf(ids, GetDlgCtrlID(h)) >= 0 && IsWindowVisible(h)) found = h;
      return true;
    }, IntPtr.Zero);
    return found;
  }

  static readonly int[] NameFields = { 0x47C, 0x480 };

  /// The visible file or folder dialog of process `pid`, or zero.
  public static IntPtr Dialog(int pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => {
      int owner; GetWindowThreadProcessId(h, out owner);
      if (found == IntPtr.Zero && owner == pid && IsWindowVisible(h) && Class(h) == "#32770"
          && Control(h, "Edit", NameFields) != IntPtr.Zero) found = h;
      return true;
    }, IntPtr.Zero);
    return found;
  }

  /// Type `names` into the dialog's name field and press OK until the dialog closes.
  public static bool Choose(IntPtr dialog, string names, int timeoutMs) {
    var watch = Stopwatch.StartNew();
    while (IsWindow(dialog)) {
      if (watch.ElapsedMilliseconds > timeoutMs) return false;
      IntPtr field = Control(dialog, "Edit", NameFields);
      if (field != IntPtr.Zero) SendMessageW(field, 0x000C, IntPtr.Zero, names);
      IntPtr ok = Control(dialog, "Button", new[] { 1 });
      if (ok != IntPtr.Zero) PostMessageW(ok, 0x00F5, IntPtr.Zero, IntPtr.Zero);
      Thread.Sleep(400);
    }
    return true;
  }
}
'@

$AE = [System.Windows.Automation.AutomationElement]
$TreeScope = [System.Windows.Automation.TreeScope]
$all = [System.Windows.Automation.Condition]::TrueCondition

$session = (Resolve-Path -LiteralPath $Session).Path
$desktopExe = Join-Path $session 'apollo-desktop.exe'
$cliExe = Join-Path $session 'apollo.exe'
$data = Join-Path $session 'data'
if (Test-Path -LiteralPath $data) { throw "data/ already exists in $session; stage a fresh session." }
$deadlineSpan = [TimeSpan]::FromSeconds($TimeoutSeconds)
$result = [ordered]@{}
$failures = New-Object System.Collections.Generic.List[string]
function Fail([string] $what) { $failures.Add($what); Write-Host "FAIL $what" }
function Pass([string] $what) { Write-Host "ok   $what" }

function Wait-Until([scriptblock] $condition, [string] $what) {
    $deadline = [DateTime]::UtcNow + $deadlineSpan
    while ([DateTime]::UtcNow -lt $deadline) {
        $value = & $condition
        if ($value) { return $value }
        Start-Sleep -Milliseconds 250
    }
    throw "timed out after $TimeoutSeconds s: $what"
}

function Get-WindowText($element) {
    $names = foreach ($e in $element.FindAll($TreeScope::Descendants, $all)) { $e.Current.Name }
    return ($names -join "`n")
}

function Find-Named($window, [string] $name) {
    $condition = New-Object System.Windows.Automation.PropertyCondition($AE::NameProperty, $name)
    return $window.FindFirst($TreeScope::Descendants, $condition)
}

function Invoke-Named($window, [string] $name) {
    $element = Wait-Until { Find-Named $window $name } "control '$name'"
    $element.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
}

function Wait-Text($window, [string] $text) {
    [void](Wait-Until { (Get-WindowText $window).Contains($text) } "text '$text'")
    Pass "window shows '$text'"
}

function Start-Desktop([hashtable] $environment) {
    $info = New-Object System.Diagnostics.ProcessStartInfo $desktopExe
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    # Another working directory: the profile must follow the executable, not the caller.
    $info.WorkingDirectory = $env:SystemRoot
    foreach ($key in @($info.EnvironmentVariables.Keys)) {
        if ($key -like 'WEBVIEW2_*') { $info.EnvironmentVariables.Remove($key) }
    }
    foreach ($key in $environment.Keys) { $info.EnvironmentVariables[$key] = $environment[$key] }
    return [System.Diagnostics.Process]::Start($info)
}

function Stop-Owned([System.Diagnostics.Process] $process) {
    if ($process -and -not $process.HasExited) {
        Write-Host "stopping owned process $($process.Id)"
        Stop-Process -Id $process.Id -Confirm:$false -ErrorAction SilentlyContinue
    }
}

function Read-Cli([string[]] $arguments) {
    $out = & $cliExe --data-dir $data @arguments
    if ($LASTEXITCODE -ne 0) { throw "apollo $($arguments -join ' ') exited $LASTEXITCODE" }
    return ($out | Out-String | ConvertFrom-Json)
}

# ---- environment ------------------------------------------------------------------------------
$version = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
$runtimeKey = 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
$result.environment = [ordered]@{
    windows = "$($version.ProductName) $($version.DisplayVersion) build $($version.CurrentBuild).$($version.UBR)"
    webview2_runtime_registered = (Get-ItemProperty $runtimeKey -ErrorAction SilentlyContinue).pv
    desktop_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $desktopExe).Hash.ToLowerInvariant()
    cli_sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $cliExe).Hash.ToLowerInvariant()
}

# ---- notes fixture ----------------------------------------------------------------------------
$notes = Join-Path $session 'inputs\notes'
New-Item -ItemType Directory -Force -Path $notes | Out-Null
Set-Content -LiteralPath (Join-Path $notes 'old.md') -Encoding UTF8 -Value "# Old policy`n`nRefunds within 14 days."
Set-Content -LiteralPath (Join-Path $notes 'new.md') -Encoding UTF8 -Value "# New policy`n`nRefunds within 30 days."

# ---- positive control: the sampler sees a connection and a UDP endpoint of a known process -----
$fixture = New-Object System.Net.Sockets.TcpListener ([System.Net.IPAddress]::Loopback), 0
$fixture.Start()
$fixturePort = $fixture.LocalEndpoint.Port
$udp = New-Object System.Net.Sockets.UdpClient 0, ([System.Net.Sockets.AddressFamily]::InterNetwork)
$control = Start-Process -PassThru -WindowStyle Hidden powershell.exe -ArgumentList @(
    '-NoProfile', '-Command',
    "`$c = New-Object Net.Sockets.TcpClient; `$c.Connect('127.0.0.1', $fixturePort); " +
    "`$u = New-Object Net.Sockets.UdpClient 0; [void]`$u.Send([byte[]](1), 1, '127.0.0.1', $(($udp.Client.LocalEndPoint).Port)); " +
    'Start-Sleep -Seconds 3')
[ReleaseProbe]::Start(-1, $control.Id, 50)
$accepted = $null
try {
    $accepted = Wait-Until { if ($fixture.Pending()) { $fixture.AcceptTcpClient() } } 'control TCP connection'
    $from = New-Object System.Net.IPEndPoint ([System.Net.IPAddress]::Any), 0
    $udp.Client.ReceiveTimeout = 10000
    [void]$udp.Receive([ref]$from)
    [void]$control.WaitForExit(10000)
} finally {
    [ReleaseProbe]::Stop()
    if ($accepted) { $accepted.Close() }
    Stop-Owned $control
}
$controlRows = @([ReleaseProbe]::Seen | Where-Object { $_ -match "^\w+ $($control.Id) " })
$tcpSeen = @($controlRows | Where-Object { $_ -like "tcp *:$fixturePort *" }).Count -gt 0
$udpSeen = @($controlRows | Where-Object { $_ -like 'udp *' }).Count -gt 0
$result.positive_control = [ordered]@{ fixture_port = $fixturePort; tcp_seen = $tcpSeen; udp_seen = $udpSeen; rows = $controlRows }
if ($tcpSeen) { Pass 'sampler saw the control TCP connection' } else { Fail 'sampler missed the control TCP connection' }
if ($udpSeen) { Pass 'sampler saw the control UDP endpoint' } else { Fail 'sampler missed the control UDP endpoint' }
[ReleaseProbe]::Seen.Clear(); [ReleaseProbe]::Members.Clear()

# ---- the release Desktop on a fresh profile -------------------------------------------------
$desktop = Start-Desktop @{}
$runnerPid = $null
[ReleaseProbe]::Start($desktop.Id, 0, 50)
try {
    $ready = $desktop.StandardOutput.ReadLineAsync()
    if (-not $ready.Wait($deadlineSpan)) { throw 'no ready line from apollo-desktop.exe' }
    $readyLine = $ready.Result | ConvertFrom-Json
    $result.ready = [ordered]@{ window = $readyLine.window; webview2 = $readyLine.webview2.version; attach_state = $readyLine.attach.state }
    if ($readyLine.window -ne 'ready') { Fail "ready line: $($ready.Result)" } else { Pass "window ready on WebView2 $($readyLine.webview2.version)" }
    $expectedUdf = Join-Path $data 'webview'
    if ([IO.Path]::GetFullPath($readyLine.webview2.user_data_folder).TrimEnd('\') -ieq $expectedUdf) { Pass 'user data folder is data\webview beside the executable' }
    else { Fail "user data folder $($readyLine.webview2.user_data_folder)" }

    $hwnd = Wait-Until { $desktop.Refresh(); if ($desktop.MainWindowHandle -ne 0) { $desktop.MainWindowHandle } } 'main window'
    $window = $AE::FromHandle($hwnd)
    $result.window_title = $window.Current.Name

    # Effective browser command line of the WebView2 browser process started for this window.
    $browser = Wait-Until {
        $tree = [ReleaseProbe]::Tree($desktop.Id)
        $ids = @($tree.Keys | Where-Object { $tree[$_] -ieq 'msedgewebview2.exe' })
        $found = foreach ($id in $ids) {
            $p = Get-CimInstance Win32_Process -Filter "ProcessId = $id"
            if ($p -and $p.CommandLine -notmatch '--type=') { $p }
        }
        @($found)[0]
    } 'WebView2 browser process'
    $line = $browser.CommandLine
    $result.browser = [ordered]@{
        executable = $browser.ExecutablePath
        file_version = (Get-Item -LiteralPath $browser.ExecutablePath).VersionInfo.FileVersion
        host_rule = $line.Contains('--host-resolver-rules="MAP * ~NOTFOUND"')
        debugging = ($line -match '--remote-debugging|--auto-open-devtools')
        net_log = ($line -match '--log-net-log')
        user_data_dir = if ($line -match '--user-data-dir="([^"]+)"') { $Matches[1] } else { $null }
    }
    if ($result.browser.host_rule) { Pass 'browser runs with the host resolver rule' } else { Fail 'host resolver rule missing' }
    if ($result.browser.debugging -or $result.browser.net_log) { Fail 'debugging or logging switch present' } else { Pass 'no debugging or logging switch' }

    # Approved IPC path: attach, then the two native picks through the production UI.
    Wait-Text $window 'Connected to this profile.'
    Invoke-Named $window "Choose folder$([char]0x2026)"
    $dialog = Wait-Until { $d = [ReleaseProbe]::Dialog($desktop.Id); if ($d -ne [IntPtr]::Zero) { $d } } 'folder dialog'
    if (-not [ReleaseProbe]::Choose($dialog, $notes, 15000)) { throw 'folder dialog did not close' }
    Wait-Text $window 'Read access granted to notes.'
    Invoke-Named $window "Choose notes$([char]0x2026)"
    $dialog = Wait-Until { $d = [ReleaseProbe]::Dialog($desktop.Id); if ($d -ne [IntPtr]::Zero) { $d } } 'notes dialog'
    $names = '"' + (Join-Path $notes 'old.md') + '" "' + (Join-Path $notes 'new.md') + '"'
    if (-not [ReleaseProbe]::Choose($dialog, $names, 15000)) { throw 'notes dialog did not close' }
    Wait-Text $window '2 notes ready.'
    Invoke-Named $window 'Continue to Home'
    Start-Sleep -Seconds 2

    $projects = Read-Cli @('project', 'list')
    $project = @($projects.data.projects)[0]
    $sources = Read-Cli @('source', 'list', '--project', $project.project_id)
    $result.cli = [ordered]@{ projects = @($projects.data.projects).Count; project_id = $project.project_id; sources = @($sources.data.sources).Count }
    if ($result.cli.projects -eq 1 -and $result.cli.sources -eq 2) { Pass 'CLI reads the project and two notes registered through the window' }
    else { Fail "CLI read $($result.cli | ConvertTo-Json -Compress)" }

    # Renderer-visible text must not carry the runner's credentials or port.
    # Read in memory only, for the comparison. Nothing from it is written out.
    $discovery = Get-Content -Raw -LiteralPath (Join-Path $data 'runtime\endpoint.json') | ConvertFrom-Json
    $runnerPid = $discovery.pid
    $text = Get-WindowText $window
    $pemLine = ($discovery.tls_ca_cert_pem -split "`n")[1].Trim()
    $port = [string]$discovery.port
    $leaks = @()
    if ($text.Contains($discovery.bearer_token)) { $leaks += 'bearer' }
    if ($text.Contains($pemLine) -or $text.Contains('BEGIN CERTIFICATE')) { $leaks += 'ca' }
    if (@($text -split '[^0-9A-Za-z]+') -contains $port) { $leaks += 'port' }
    $result.window_text = [ordered]@{ characters = $text.Length; leaks = $leaks }
    if ($leaks.Count -eq 0) { Pass 'window text has no bearer, CA or port' } else { Fail "window text contains $($leaks -join ', ')" }
    $discovery = $null
    Start-Sleep -Seconds 2
} finally {
    [ReleaseProbe]::Stop()
    $desktop.Refresh()
    if (-not $desktop.HasExited) {
        [void]$desktop.CloseMainWindow()
        if (-not $desktop.WaitForExit(15000)) { Stop-Owned $desktop }
    }
    $result.desktop_exit = if ($desktop.HasExited) { $desktop.ExitCode } else { $null }
}

$members = [ReleaseProbe]::Members
$rows = @([ReleaseProbe]::Seen)
$webviewIds = @($members.Keys | Where-Object { $members[$_] -ieq 'msedgewebview2.exe' })
$webviewRows = @($rows | Where-Object { $webviewIds -contains [int](($_ -split ' ')[1]) })
$desktopRows = @($rows | Where-Object { [int](($_ -split ' ')[1]) -eq $desktop.Id })
$runnerPort = if ($port) { [int]$port } else { -1 }
$offLoopback = @($desktopRows | Where-Object { $_ -like 'tcp *' -and ($_ -split ' ')[3] -notmatch "^(127\.0\.0\.1|\[::1\]):$runnerPort$" })
$result.endpoints = [ordered]@{
    samples = [ReleaseProbe]::Samples
    processes = @($members.Keys | ForEach-Object { "$_ $($members[$_])" })
    webview = $webviewRows
    desktop = $desktopRows
}
if ($webviewIds.Count -lt 2) { Fail "only $($webviewIds.Count) WebView2 processes observed" }
if ($webviewRows.Count -eq 0) { Pass "no TCP or UDP endpoint in $($webviewIds.Count) WebView2 processes over $([ReleaseProbe]::Samples) samples" }
else { Fail "WebView2 endpoints: $($webviewRows -join '; ')" }
if ($offLoopback.Count -eq 0) { Pass 'Desktop TCP only to the runner on loopback' } else { Fail "Desktop TCP: $($offLoopback -join '; ')" }

# ---- an override that would open a debugging port is refused --------------------------------
[ReleaseProbe]::Seen.Clear(); [ReleaseProbe]::Members.Clear()
$refused = Start-Desktop @{ WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=0' }
[ReleaseProbe]::Start($refused.Id, 0, 50)
try {
    # The launcher prints the typed error, then shows it in a dialog that waits for the owner.
    $line = $refused.StandardOutput.ReadLineAsync()
    $output = if ($line.Wait($deadlineSpan)) { [string]$line.Result } else { '' }
    [void](Wait-Until { $refused.Refresh(); $refused.HasExited -or $refused.MainWindowHandle -ne 0 } 'refusal dialog or exit')
    $dialogShown = -not $refused.HasExited -and $refused.MainWindowHandle -ne 0
    Start-Sleep -Seconds 2
    if (-not $refused.HasExited) { [void]$refused.CloseMainWindow() }
    $exited = $refused.WaitForExit(15000)
} finally { [ReleaseProbe]::Stop(); Stop-Owned $refused }
$refusedMembers = [ReleaseProbe]::Members
$listening = @([ReleaseProbe]::Seen | Where-Object { $_ -like 'tcp * LISTEN' })
$result.override = [ordered]@{
    exited = $exited
    error_dialog = $dialogShown
    exit_code = if ($exited) { $refused.ExitCode } else { $null }
    refused = $output.Contains('webview2_override_refused')
    webview_started = @($refusedMembers.Values | Where-Object { $_ -ieq 'msedgewebview2.exe' }).Count
    listening = $listening
}
if ($exited -and $result.override.refused -and $result.override.webview_started -eq 0 -and $listening.Count -eq 0) {
    Pass 'debugging override refused before any WebView2 process or listening port'
} else { Fail "override: $($result.override | ConvertTo-Json -Compress)" }

# ---- the runner that the Desktop started stays ours to stop --------------------------------
if ($runnerPid) {
    & $cliExe --data-dir $data shutdown | Out-Null
    $result.runner_shutdown_exit = $LASTEXITCODE
    $runner = Get-Process -Id $runnerPid -ErrorAction SilentlyContinue
    if ($runner -and -not $runner.WaitForExit(15000)) { Fail "runner $runnerPid still running" }
}
$fixture.Stop(); $udp.Close()

$result.failures = @($failures)
$result | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $OutFile -Encoding UTF8
if ($failures.Count -gt 0) { Write-Host "$($failures.Count) failure(s); summary in $OutFile"; exit 1 }
Write-Host "all checks passed; summary in $OutFile"
