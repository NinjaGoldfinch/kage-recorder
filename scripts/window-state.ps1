#Requires -Version 7
<#
.SYNOPSIS
  Says whether an app's main window is hidden or minimised, and can restore or
  close it.

.DESCRIPTION
  For scripts/player-webview2.mjs, which minimises and closes the window from its
  own page but may not restore it: the page has no permission to, and is given
  none.

  The window is found among all the process's top-level windows by its title,
  `Kage`, and by not being a tool window. `Process.MainWindowHandle` will not do:
  the windowing library gives the same process an invisible helper window that
  is visible by style and has no owner, and that one is never minimised.

  Prints two words: `hidden`, `minimised` or `normal`, then `foreground` or
  `background`.

.PARAMETER ProcessId
  The window process.

.PARAMETER Restore
  Restore the window, and ask for it to be in the foreground, before saying what
  state it is in. Windows may refuse the foreground.

.PARAMETER Close
  Ask the window to close, as its close button does, and print `closing`. For
  scripts/smoke-quit.ps1.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [int]$ProcessId,
    [switch]$Restore,
    [switch]$Close
)

$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

public static class KageWindows
{
    delegate bool EnumProc(IntPtr hwnd, IntPtr lparam);

    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lparam);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)]
    static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")]
    static extern IntPtr GetWindowLongPtr(IntPtr hwnd, int index);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr hwnd, int command);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll", EntryPoint = "PostMessageW")]
    public static extern bool PostMessage(IntPtr hwnd, uint message, IntPtr wparam, IntPtr lparam);

    public class Window
    {
        public IntPtr Handle;
        public string Title;
        public long ExStyle;
    }

    public static List<Window> Of(uint processId)
    {
        var found = new List<Window>();
        EnumWindows((hwnd, lparam) =>
        {
            uint pid;
            GetWindowThreadProcessId(hwnd, out pid);
            if (pid == processId)
            {
                var title = new StringBuilder(256);
                GetWindowText(hwnd, title, title.Capacity);
                found.Add(new Window
                {
                    Handle = hwnd,
                    Title = title.ToString(),
                    ExStyle = GetWindowLongPtr(hwnd, -20).ToInt64(),
                });
            }
            return true;
        }, IntPtr.Zero);
        return found;
    }
}
'@

$WS_EX_TOOLWINDOW = 0x80
$SW_RESTORE = 9

$all = @([KageWindows]::Of($ProcessId))
$main = @($all | Where-Object { $_.Title -ceq 'Kage' -and -not ($_.ExStyle -band $WS_EX_TOOLWINDOW) })
if ($main.Count -ne 1) {
    $list = ($all | ForEach-Object { "'$($_.Title)' exstyle=0x$($_.ExStyle.ToString('X'))" }) -join '; '
    throw "expected one 'Kage' window in process $ProcessId, found $($main.Count). Its windows: $list"
}

$handle = $main[0].Handle
if ($Close) {
    $WM_CLOSE = 0x10
    [void][KageWindows]::PostMessage($handle, $WM_CLOSE, [IntPtr]::Zero, [IntPtr]::Zero)
    return 'closing'
}
if ($Restore) {
    [void][KageWindows]::ShowWindow($handle, $SW_RESTORE)
    [void][KageWindows]::SetForegroundWindow($handle)
}
$state = if (-not [KageWindows]::IsWindowVisible($handle)) { 'hidden' }
    elseif ([KageWindows]::IsIconic($handle)) { 'minimised' }
    else { 'normal' }
$front = if ([KageWindows]::GetForegroundWindow() -eq $handle) { 'foreground' } else { 'background' }
"$state $front"
