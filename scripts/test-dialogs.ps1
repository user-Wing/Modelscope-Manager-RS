# Interactive Windows smoke test. Targets only a freshly copied executable with an
# empty profile. The real shell dialogs exercise the message loop absent in GPUI mocks.
[CmdletBinding()]
param([string]$Exe = (Join-Path (Split-Path -Parent $PSScriptRoot) 'target\release\modelscope-manager.exe'))
$ErrorActionPreference = 'Stop'

if (-not ('ManagerWindowTest' -as [type])) {
    Add-Type @"
using System;
using System.Threading;
using System.Runtime.InteropServices;
public static class ManagerWindowTest {
    delegate bool Callback(IntPtr hwnd, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(Callback fn, IntPtr data);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out int pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, System.Text.StringBuilder name, int size);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool ShowWindowAsync(IntPtr hwnd, int cmd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hwnd, int msg, int w, int l);
    [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr SendMessage(IntPtr hwnd, int msg, IntPtr w, string l);
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr hwnd, int id);
    [DllImport("user32.dll")] public static extern int GetDpiForWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, [Out]int[] rect);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr ctx);
    public static IntPtr Find(int pid, bool dialog) {
        IntPtr win = IntPtr.Zero;
        EnumWindows((w, _) => {
            int p;
            GetWindowThreadProcessId(w, out p);
            if (p == pid && (!dialog || IsWindowVisible(w))) {
                var n = new System.Text.StringBuilder(200);
                GetClassName(w, n, 200);
                int[] rect = new int[4];
                GetClientRect(w, rect);
                if ((n.ToString() == "#32770") == dialog && rect[2] > 250) { win = w; return false; }
            }
            return true;
        }, IntPtr.Zero);
        return win;
    }
    public static void Click(IntPtr w, double x, double y) {
        int pt = (int)x + ((int)y << 16);
        PostMessage(w, 512, 0, pt); Thread.Sleep(60);
        PostMessage(w, 513, 1, pt); Thread.Sleep(60);
        PostMessage(w, 514, 0, pt); Thread.Sleep(280);
    }
}
"@
}

function Wait-ManagerWindow([bool]$Dialog) {
    for ($i = 0; $i -lt 100; $i++) {
        if ($proc.HasExited) { throw "Manager crashed or exited. Code $($proc.ExitCode)" }
        $handle = [ManagerWindowTest]::Find($proc.Id, $Dialog)
        if ($handle -ne 0) { return $handle }
        Start-Sleep -Milliseconds 100
    }
    throw "Window did not appear. Dialog = $Dialog"
}

$temp = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
$path = Join-Path $temp ("manager-ui-" + [guid]::NewGuid().ToString('N'))
$dir = [IO.Directory]::CreateDirectory($path).FullName
$bin = Join-Path $dir 'manager-test.exe'
$cfg = Join-Path $dir 'data\manager-rs.json'
$proc = $null
$dpi = [ManagerWindowTest]::SetThreadDpiAwarenessContext(-4)
try {
    Copy-Item -LiteralPath $Exe -Destination $bin
    $null = [IO.Directory]::CreateDirectory((Split-Path -Parent $cfg))
    $preset = @{settings = @{download = $dir}} | ConvertTo-Json
    [IO.File]::WriteAllText($cfg, $preset)
    $proc = Start-Process -FilePath $bin -WorkingDirectory $dir -WindowStyle Hidden -PassThru
    $w = Wait-ManagerWindow $false
    $null = [ManagerWindowTest]::ShowWindowAsync($w, 4)
    Start-Sleep -Milliseconds 700
    $rect = [int[]]::new(4)
    $null = [ManagerWindowTest]::GetClientRect($w, $rect)
    $s = [ManagerWindowTest]::GetDpiForWindow($w) / 96
    $width = $rect[2]
    $height = $rect[3]
    [ManagerWindowTest]::Click($w, 80*$s, $height-105*$s)
    foreach ($field in 'player', 'download') {
        $y = if ($field -eq 'player') { 245 } else { 187 }
        foreach ($accept in $false, $true) {
            $before = (Get-FileHash -LiteralPath $cfg).Hash
            [ManagerWindowTest]::Click($w, $width-69*$s, $y*$s)
            $dialog = Wait-ManagerWindow $true
            # Keep the dialog open across several GPUI refresh ticks.
            Start-Sleep -Milliseconds 650
            if ($accept) {
                $control = if ($field -eq 'player') { 1148 } else { 1152 }
                $target = if ($field -eq 'player') { $bin } else { "$dir\data" }
                $edit = [ManagerWindowTest]::GetDlgItem($dialog, $control)
                if ($edit -eq 0) { throw 'No path input' }
                $null = [ManagerWindowTest]::SendMessage($edit, 12, 0, $target)
                Start-Sleep -Milliseconds 350
                $null = [ManagerWindowTest]::PostMessage($dialog, 273, 1, 0)
            } else {
                $null = [ManagerWindowTest]::PostMessage($dialog, 16, 0, 0)
            }
            Start-Sleep -Milliseconds 900
            # The folder picker can first navigate into the supplied directory.
            if ($accept -and $field -eq 'download' -and [ManagerWindowTest]::Find($proc.Id, $true) -eq $dialog) {
                $null = [ManagerWindowTest]::PostMessage($dialog, 273, 1, 0)
                Start-Sleep -Milliseconds 900
            }
            if ($proc.HasExited -or !$proc.Responding -or [ManagerWindowTest]::Find($proc.Id, $true) -ne 0) {
                throw "Picker failed for $field"
            }
            if ($accept) {
                $selected = (Get-Content -Raw -LiteralPath $cfg | ConvertFrom-Json).settings.$field
                if ($selected -ne $target) { throw "Incorrect $field path" }
            } elseif ((Get-FileHash -LiteralPath $cfg).Hash -ne $before) { throw 'Cancel changed settings' }
        }
        "Passed $field picker, cancel and accept"
    }
    $null = $proc.CloseMainWindow()
    Start-Sleep -Milliseconds 450
    if ($proc.HasExited) { throw 'Missing close prompt' }
    [ManagerWindowTest]::Click($w, $width/2+145*$s, $height/2+70*$s)
    Start-Sleep -Milliseconds 450
    if ($proc.HasExited -or [ManagerWindowTest]::IsWindowVisible($w)) { throw 'Minimize to tray failed' }
    # Simulate the shell's double-click callback (see src/tray/native.rs).
    $null = [ManagerWindowTest]::PostMessage($w, 0x8265, 1, 515)
    Start-Sleep -Milliseconds 800
    if ($proc.HasExited -or ![ManagerWindowTest]::IsWindowVisible($w)) { throw 'Restore failed' }
    $null = $proc.CloseMainWindow()
    Start-Sleep -Milliseconds 450
    [ManagerWindowTest]::Click($w, $width/2-167*$s, $height/2+70*$s)
    if (!$proc.WaitForExit(3500) -or $proc.ExitCode -ne 0) { throw 'Quit failed' }
    'Passed close prompt, minimize, restore and quit'
} finally {
    $null = [ManagerWindowTest]::SetThreadDpiAwarenessContext($dpi)
    if ($proc -and !$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
    $scratch = Get-Item -LiteralPath $dir -Force
    if ($scratch.FullName -ne $path -or ($scratch.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
        throw 'Unexpected temporary directory'
    }
    Remove-Item -LiteralPath $scratch.FullName -Recurse -Force
}
