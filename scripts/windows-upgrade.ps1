param(
    [Parameter(Mandatory)][string]$Beta,
    [Parameter(Mandatory)][string]$BetaVersion,
    [Parameter(Mandatory)][string]$StableFixture,
    [Parameter(Mandatory)][string]$RollbackFixture,
    [Parameter(Mandatory)][string]$Logs
)
$ErrorActionPreference = 'Stop'
$Beta = (Resolve-Path $Beta).Path
$StableFixture = (Resolve-Path $StableFixture).Path
$RollbackFixture = (Resolve-Path $RollbackFixture).Path
$Logs = (Resolve-Path $Logs).Path
$settings = Join-Path $env:LOCALAPPDATA 'ImageTwin\scan-options.json'
$original = if (Test-Path $settings) { [System.IO.File]::ReadAllBytes($settings) } else { $null }
$app = Join-Path $env:ProgramFiles 'ImageTwin\imagetwin.exe'

function Invoke-Msi($action, $package, $name) {
    $log = Join-Path $Logs "$name.log"
    $process = Start-Process msiexec.exe -ArgumentList "$action `"$package`" /qn /norestart /l*v `"$log`"" -Wait -PassThru
    $process.ExitCode
}

function Assert-InstalledVersion($expected) {
    $installed = @(Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*' |
        Where-Object { $_.DisplayName -eq 'ImageTwin' })
    if ($installed.Count -ne 1 -or $installed[0].DisplayVersion -ne $expected -or !(Test-Path $app)) {
        throw "Expected one installed ImageTwin product at version $expected"
    }
}

try {
    if ((Invoke-Msi /i $Beta beta-install) -ne 0) { throw 'Beta install failed' }
    Assert-InstalledVersion $BetaVersion
    New-Item -ItemType Directory -Force (Split-Path $settings) | Out-Null
    '{"enabled":true,"threshold":193}' | Set-Content -Encoding ascii $settings
    $hash = (Get-FileHash $settings).Hash

    $appHash = (Get-FileHash $app).Hash
    if ((Invoke-Msi /i $RollbackFixture rollback) -ne 1603) { throw 'Expected rollback fixture to fail' }
    if (!(Select-String -Path (Join-Path $Logs 'rollback.log') -SimpleMatch 'Intentional ImageTwin rollback test failure.' -Quiet)) {
        throw 'Upgrade failed before reaching the rollback fixture'
    }
    Assert-InstalledVersion $BetaVersion
    if ((Get-FileHash $app).Hash -ne $appHash -or (Get-FileHash $settings).Hash -ne $hash) {
        throw 'Rollback changed the prior executable or settings'
    }

    if ((Invoke-Msi /i $StableFixture stable-upgrade) -ne 0) { throw 'Stable-version fixture upgrade failed' }
    Assert-InstalledVersion '1.0.0'
    if ((Get-FileHash $settings).Hash -ne $hash) { throw 'Upgrade changed scan settings' }

    if ((Invoke-Msi /i $Beta downgrade) -eq 0) { throw 'Downgrade unexpectedly succeeded' }
    Assert-InstalledVersion '1.0.0'
    if ((Invoke-Msi /x $StableFixture stable-uninstall) -ne 0 -or (Test-Path $app)) {
        throw 'Stable-version fixture uninstall failed'
    }
    if ((Get-FileHash $settings).Hash -ne $hash) { throw 'Uninstall changed scan settings' }
} finally {
    if (Test-Path $app) {
        Invoke-Msi /x $StableFixture cleanup-stable | Out-Null
        Invoke-Msi /x $Beta cleanup-beta | Out-Null
    }
    if ($null -ne $original) {
        [System.IO.File]::WriteAllBytes($settings, $original)
    } elseif (Test-Path $settings) {
        Remove-Item $settings
    }
}
