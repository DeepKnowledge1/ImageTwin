param([int] $AppProcessId)

$ErrorActionPreference = 'Stop'
$App = Get-Process -Id $AppProcessId

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class ImageTwinSmoke {
    [StructLayout(LayoutKind.Sequential)]
    public struct Rect { public int Left, Top, Right, Bottom; }
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr window, out Rect rect);
    [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr window, IntPtr after, int x, int y, int width, int height, uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, IntPtr extra);
    [DllImport("user32.dll")] public static extern int GetSystemMetrics(int index);
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr window);
}
'@

[ImageTwinSmoke]::SetProcessDPIAware() | Out-Null
$window = $App.MainWindowHandle
Write-Host "Window DPI: $([ImageTwinSmoke]::GetDpiForWindow($window))"
$screenWidth = [ImageTwinSmoke]::GetSystemMetrics(0)
$screenHeight = [ImageTwinSmoke]::GetSystemMetrics(1)
$width = [Math]::Min(1150, $screenWidth - 24)
$height = [Math]::Min(760, $screenHeight - 48)
[ImageTwinSmoke]::SetWindowPos($window, [IntPtr]::Zero, 8, 8, $width, $height, 0x0040) | Out-Null
$shell = New-Object -ComObject WScript.Shell
$shell.AppActivate($App.Id) | Out-Null

function Save-Window([string] $Path) {
    Start-Sleep -Milliseconds 450
    $rect = New-Object ImageTwinSmoke+Rect
    if (![ImageTwinSmoke]::GetWindowRect($window, [ref] $rect)) { throw 'Window rectangle unavailable' }
    $bitmap = [Drawing.Bitmap]::new($rect.Right - $rect.Left, $rect.Bottom - $rect.Top)
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
        $graphics.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bitmap.Size)
        $bitmap.Save($Path, [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $graphics.Dispose()
        $bitmap.Dispose()
    }
}

function Find-Control($Root, [scriptblock] $Match) {
    $deadline = [DateTime]::UtcNow.AddSeconds(12)
    do {
        try {
            $nodes = $Root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)
            foreach ($item in $nodes) {
                if (& $Match $item) { return $item }
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
        Start-Sleep -Milliseconds 200
    } while ([DateTime]::UtcNow -lt $deadline)
    throw "Control unavailable: $Match"
}

function Click-Control($Node) {
    $rect = $Node.Current.BoundingRectangle
    if ($rect.IsEmpty) { throw 'Control has no visible bounds' }
    [ImageTwinSmoke]::SetCursorPos([int]($rect.X + $rect.Width / 2), [int]($rect.Y + $rect.Height / 2)) | Out-Null
    [ImageTwinSmoke]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
    [ImageTwinSmoke]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
}

$destination = Join-Path (Get-Location) 'dist'
Save-Window (Join-Path $destination 'ImageTwin-startup.png')
$fixtureParent = Join-Path $env:RUNNER_TEMP 'ImageTwin-ui-fixtures'
$fixture = Join-Path $fixtureParent 'ImageTwin-review-fixture'
New-Item -ItemType Directory -Path $fixture -Force | Out-Null
$bitmap = [Drawing.Bitmap]::new(480, 320)
$graphics = [Drawing.Graphics]::FromImage($bitmap)
try {
    $graphics.Clear([Drawing.Color]::SteelBlue)
    $graphics.FillEllipse([Drawing.Brushes]::Gold, 132, 70, 215, 170)
    $bitmap.Save((Join-Path $fixture 'photo.png'), [Drawing.Imaging.ImageFormat]::Png)
} finally {
    $graphics.Dispose()
    $bitmap.Dispose()
}
Copy-Item (Join-Path $fixture 'photo.png') (Join-Path $fixture 'photo-copy.png')

$root = [Windows.Automation.AutomationElement]::FromHandle($window)
Click-Control (Find-Control $root { param($element) $element.Current.Name -eq 'Add folders' })
$desktop = [Windows.Automation.AutomationElement]::RootElement
$dialog = Find-Control $desktop {
    param($element)
    $element.Current.ProcessId -eq $App.Id -and $element.Current.ClassName -eq '#32770'
}
# Multi-folder selection needs a selected folder item in the dialog.
$shell.AppActivate($App.Id) | Out-Null
$shell.SendKeys('%d')
Start-Sleep -Milliseconds 250
Set-Clipboard -Value $fixtureParent
$shell.SendKeys('^v')
$shell.SendKeys('{ENTER}')
$fixtureItem = Find-Control $dialog {
    param($element)
    $element.Current.Name -eq 'ImageTwin-review-fixture'
}
Click-Control $fixtureItem
$selectFolder = Find-Control $dialog {
    param($element)
    $element.Current.Name -in @('Select Folder', 'Choose Folder')
}
$selectFolder.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
Find-Control $root { param($element) $element.Current.Name -like '*ImageTwin-review-fixture*' } | Out-Null
Click-Control (Find-Control $root { param($element) $element.Current.Name -eq 'Start scan' -and $element.Current.IsEnabled })
Click-Control (Find-Control $root { param($element) $element.Current.Name -like 'Exact duplicates*2 copies*' })
Find-Control $root { param($element) $element.Current.Name -eq 'Copy full path' } | Out-Null
Save-Window (Join-Path $destination 'ImageTwin-results.png')
[ImageTwinSmoke]::SetWindowPos($window, [IntPtr]::Zero, 8, 8, 820, 600, 0x0040) | Out-Null
Find-Control $root { param($element) $element.Current.Name -eq 'Copy full path' -and !$element.Current.IsOffscreen } | Out-Null
Write-Host 'Startup, folder picker, results comparison and resized comparison verified.'
