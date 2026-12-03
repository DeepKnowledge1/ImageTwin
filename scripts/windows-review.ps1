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
    [DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr window, int id);
    [DllImport("user32.dll")] public static extern bool IsWindowEnabled(IntPtr window);
    [DllImport("user32.dll", SetLastError = true)] public static extern bool PostMessage(IntPtr window, uint message, IntPtr wParam, IntPtr lParam);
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
    if ($Node.Current.IsOffscreen) { throw "Control is offscreen: $($Node.Current.Name)" }
    $rect = $Node.Current.BoundingRectangle
    if ($rect.IsEmpty) { throw 'Control has no visible bounds' }
    [ImageTwinSmoke]::SetCursorPos([int]($rect.X + $rect.Width / 2), [int]($rect.Y + $rect.Height / 2)) | Out-Null
    [ImageTwinSmoke]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero)
    [ImageTwinSmoke]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero)
}

function Activate-AppControl($Node) {
    $invoke = $null
    $toggle = $null
    if ($Node.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref] $toggle)) {
        $toggle.Toggle()
    } elseif ($Node.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref] $invoke)) {
        $invoke.Invoke()
    } else {
        Click-Control $Node
    }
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
$desktop = [Windows.Automation.AutomationElement]::RootElement

function Find-AppControl([string] $Name, [bool] $Enabled = $true) {
    Find-Control $root {
        param($element)
        $element.Current.Name -eq $Name -and $element.Current.IsEnabled -eq $Enabled
    }
}
function Find-AppButton([string] $Name, [bool] $Enabled = $true) {
    try {
        Find-Control $root {
            param($element)
            $element.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and
                $element.Current.Name -eq $Name -and $element.Current.IsEnabled -eq $Enabled
        }
    } catch {
        throw "ImageTwin button '$Name' did not reach enabled=$Enabled. $_"
    }
}
function Open-FolderPicker {
    Click-Control (Find-AppButton 'Add folders')
    Find-Control $desktop {
        param($element)
        $element.Current.ProcessId -eq $App.Id -and $element.Current.Name -eq 'Add folders to ImageTwin'
    }
}

Find-AppButton 'Start scan' $false | Out-Null
$dialog = Open-FolderPicker
$cancel = Find-Control $dialog { param($element) $element.Current.Name -eq 'Cancel' }
Click-Control $cancel
Find-AppButton 'Add folders' | Out-Null
Write-Host 'First-launch picker and dialog cancellation verified.'

$dialog = Open-FolderPicker
$fixtureItem = Find-Control $dialog { param($element) $element.Current.Name -eq 'ImageTwin-review-fixture' }
$selectionPattern = $null
if ($fixtureItem.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref] $selectionPattern)) {
    $selectionPattern.Select()
    if (!$selectionPattern.Current.IsSelected) { throw 'The fixture folder was not selected.' }
} else {
    Click-Control $fixtureItem
}
# The native file dialog uses IDOK for its accept action. Its UIA label
# varies by Windows version and can be exposed outside the selected view.
$dialogHandle = [IntPtr] $dialog.Current.NativeWindowHandle
$accept = [ImageTwinSmoke]::GetDlgItem($dialogHandle, 1)
if ($accept -ne [IntPtr]::Zero -and [ImageTwinSmoke]::IsWindowEnabled($accept)) {
    # WM_COMMAND with BN_CLICKED and the IDOK control handle.
    if (![ImageTwinSmoke]::PostMessage($dialogHandle, 0x0111, [IntPtr] 1, $accept)) {
        throw 'Could not invoke the native folder picker accept action.'
    }
} else {
    $selectFolder = Find-Control $dialog {
        param($element)
        $element.Current.ControlType -eq [Windows.Automation.ControlType]::Button -and
            ($element.Current.AutomationId -eq '1' -or
                $element.Current.Name -in @('Select Folder', 'Choose Folder', 'Open')) -and
            $element.Current.IsEnabled
    }
    $invoke = $null
    if ($selectFolder.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref] $invoke)) {
        $invoke.Invoke()
    } else {
        Click-Control $selectFolder
    }
}
Find-Control $root { param($element) $element.Current.Name -like '*ImageTwin-review-fixture*' } | Out-Null
Write-Host 'The selected folder is visible in ImageTwin.'
Click-Control (Find-AppButton 'Start scan')

$group = Find-Control $root {
    param($element)
    $element.Current.Name -like 'Exact duplicates*2 copies*'
}
Click-Control $group
Find-AppButton 'Copy full path' | Out-Null
Save-Window (Join-Path $destination 'ImageTwin-results.png')
$fitWidth = [Math]::Min(820, $width)
$fitHeight = [Math]::Min(600, $height)
if (![ImageTwinSmoke]::SetWindowPos($window, [IntPtr]::Zero, 8, 8, $fitWidth, $fitHeight, 0x0040)) {
    throw 'Could not resize the comparison window.'
}
Start-Sleep -Milliseconds 450
$copy = Find-AppButton 'Copy full path'
if ($copy.Current.IsOffscreen) { throw 'The copy-path action is offscreen after resizing.' }
$expectedPaths = @(
    (Join-Path $fixture 'photo.png')
    (Join-Path $fixture 'photo-copy.png')
)
Set-Clipboard -Value ([Guid]::NewGuid().ToString())
Click-Control $copy
# Windows delivers the click before the app processes its clipboard output.
$deadline = [DateTime]::UtcNow.AddSeconds(5)
do {
    Start-Sleep -Milliseconds 200
    # Another process can briefly hold the clipboard open.
    $copiedPath = Get-Clipboard -Raw -ErrorAction SilentlyContinue
    if ($copiedPath -in $expectedPaths) { break }
} while ([DateTime]::UtcNow -lt $deadline)
if ($copiedPath -notin $expectedPaths) {
    Save-Window (Join-Path $destination 'ImageTwin-copy-path-failure.png')
    throw 'Copy full path did not copy either exact fixture path after resizing.'
}
[ImageTwinSmoke]::SetWindowPos($window, [IntPtr]::Zero, 8, 8, $width, $height, 0x0040) | Out-Null
Write-Host 'Native folder selection, scan, comparison, resizing and path copy verified.'

try {
    Activate-AppControl (Find-AppButton 'Exact')
    Activate-AppControl (Find-AppButton 'Select visible results')
    Find-AppControl '2 selected' | Out-Null
    Activate-AppControl (Find-AppButton 'Clear selection')
    Activate-AppControl (Find-AppButton 'All matches')
    Activate-AppControl (Find-AppButton 'Select all in group')
    Find-AppControl '2 selected' | Out-Null
    Activate-AppControl (Find-AppButton 'Move to Recycle Bin')
    Find-AppControl 'Move 2 files to the Recycle Bin?' | Out-Null
    Find-AppControl 'All remaining copies selected in 1 group' | Out-Null
    Find-AppButton 'Confirm recycling' $false | Out-Null
    Save-Window (Join-Path $destination 'ImageTwin-confirmation.png')
    Activate-AppControl (Find-AppControl 'Allow recycling every copy in these groups')
    Find-AppButton 'Confirm recycling' | Out-Null
    Activate-AppControl (Find-AppButton 'Cancel')
    Activate-AppControl (Find-AppButton 'Move to Recycle Bin')
    Find-AppButton 'Confirm recycling' $false | Out-Null
    Activate-AppControl (Find-AppButton 'Cancel')
    Activate-AppControl (Find-AppButton 'Clear group selection')
    Find-AppButton 'Move to Recycle Bin' $false | Out-Null
    Activate-AppControl (Find-AppButton 'Recycle exact duplicates, keep recommended')
    Find-AppControl 'Move 1 file to the Recycle Bin?' | Out-Null
    Find-AppButton 'Confirm recycling' | Out-Null
    Activate-AppControl (Find-AppButton 'Cancel')
    if (!(Test-Path (Join-Path $fixture 'photo.png')) -or !(Test-Path (Join-Path $fixture 'photo-copy.png'))) {
        throw 'Cancelling bulk recycling should leave both disposable files in place.'
    }
    Activate-AppControl (Find-AppButton 'Select all')
    Find-AppControl '2 selected' | Out-Null
    Activate-AppControl (Find-AppButton 'Clear selection')
    Find-AppButton 'Move to Recycle Bin' $false | Out-Null
    Activate-AppControl (Find-AppButton 'Select all')
    Activate-AppControl (Find-AppControl 'Select photo.png for removal')
    Find-AppControl '1 selected' | Out-Null
    Activate-AppControl (Find-AppButton 'Move to Recycle Bin')
    Find-AppControl 'Move 1 file to the Recycle Bin?' | Out-Null
    Activate-AppControl (Find-AppButton 'Confirm recycling')
    Find-AppControl 'No duplicates found' | Out-Null
} catch {
    Write-Host 'ImageTwin controls at the time of failure:'
    foreach ($node in $root.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
        try {
            $state = $node.Current
            if ($state.Name) {
                Write-Host "$($state.ControlType.ProgrammaticName): $($state.Name) [enabled=$($state.IsEnabled), offscreen=$($state.IsOffscreen)]"
            }
        } catch [Windows.Automation.ElementNotAvailableException] {}
    }
    throw
}
if ((Test-Path (Join-Path $fixture 'photo-copy.png')) -or !(Test-Path (Join-Path $fixture 'photo.png'))) {
    throw 'Review did not recycle only the selected disposable copy.'
}
Click-Control (Find-AppButton 'Start scan')
Find-AppControl 'No duplicates found' | Out-Null
Write-Host 'Keep-one safeguard, per-batch override, one-copy recycling and zero-match rescan verified.'

$healthy = Join-Path $fixture 'photo.png'
$healthyHash = (Get-FileHash -LiteralPath $healthy).Hash
$bytes = [IO.File]::ReadAllBytes($healthy)
$truncated = [byte[]]::new(24)
[Array]::Copy($bytes, $truncated, $truncated.Length)
$damaged = Join-Path $fixture 'damaged.png'
[IO.File]::WriteAllBytes($damaged, $truncated)
$kept = Join-Path $fixture 'keep-damaged.png'
[IO.File]::WriteAllBytes($kept, $truncated)
$keptHash = (Get-FileHash -LiteralPath $kept).Hash
Activate-AppControl (Find-AppButton 'Find damaged images')
Activate-AppControl (Find-AppButton 'Select all')
Find-AppControl '2 selected' | Out-Null
Activate-AppControl (Find-AppControl 'Select keep-damaged.png for removal')
Find-AppControl '1 selected' | Out-Null
Activate-AppControl (Find-AppButton 'Move to Recycle Bin')
Find-AppControl 'Move 1 file to the Recycle Bin?' | Out-Null
Activate-AppControl (Find-AppButton 'Confirm recycling')
Find-Control $root { param($element) $element.Current.Name -like '1 moved to the Recycle Bin*0 failed' } | Out-Null
if ((Test-Path -LiteralPath $damaged) -or (Get-FileHash -LiteralPath $kept).Hash -ne $keptHash) {
    throw 'Partial selection should recycle the selected damaged file and preserve the unchecked file.'
}
Activate-AppControl (Find-AppButton 'Recycle all flagged images')
Find-AppControl 'Move 1 file to the Recycle Bin?' | Out-Null
Activate-AppControl (Find-AppButton 'Confirm recycling')
Find-AppControl 'No damaged images detected' | Out-Null
if ((Test-Path -LiteralPath $kept) -or (Get-FileHash -LiteralPath $healthy).Hash -ne $healthyHash) {
    throw 'Bulk damaged-image recycling did not preserve the healthy image.'
}
Write-Host 'Damaged image detection, bulk confirmation and healthy-image preservation verified.'

$healthyBackup = Join-Path $fixtureParent 'healthy-preserved.png'
Move-Item -LiteralPath $healthy -Destination $healthyBackup -Force
try {
    $blank = [Drawing.Bitmap]::new(200, 120)
    $graphics = [Drawing.Graphics]::FromImage($blank)
    try {
        $graphics.Clear([Drawing.Color]::FromArgb(100, 130, 160))
        $blank.Save((Join-Path $fixture 'keep-blank.png'), [Drawing.Imaging.ImageFormat]::Png)
    } finally {
        $graphics.Dispose()
        $blank.Dispose()
    }
    $keepBlank = Join-Path $fixture 'keep-blank.png'
    $removeBlank = Join-Path $fixture 'remove-blank.png'
    Copy-Item -LiteralPath $keepBlank -Destination $removeBlank
    $keepBlankHash = (Get-FileHash -LiteralPath $keepBlank).Hash
    Activate-AppControl (Find-AppButton 'Find images without people')
    Activate-AppControl (Find-AppButton 'Select all')
    Find-AppControl '2 selected' | Out-Null
    Activate-AppControl (Find-AppControl 'Select keep-blank.png for removal')
    Find-AppControl '1 selected' | Out-Null
    Activate-AppControl (Find-AppButton 'Move to Recycle Bin')
    Find-AppControl 'Move 1 file to the Recycle Bin?' | Out-Null
    Activate-AppControl (Find-AppButton 'Confirm recycling')
    Find-Control $root { param($element) $element.Current.Name -like '1 moved to the Recycle Bin*0 failed' } | Out-Null
    if ((Test-Path -LiteralPath $removeBlank) -or (Get-FileHash -LiteralPath $keepBlank).Hash -ne $keepBlankHash) {
        throw 'Partial selection should preserve the unchecked person-detection candidate.'
    }
} finally {
    Move-Item -LiteralPath $healthyBackup -Destination $healthy -Force
}
