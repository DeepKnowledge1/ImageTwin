$ErrorActionPreference = 'Stop'
$model = Join-Path $PSScriptRoot '../assets/yolox_tiny.onnx'
$sha256 = '427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7'
if ((Test-Path $model) -and (Get-FileHash -Algorithm SHA256 $model).Hash -eq $sha256) { exit 0 }
$temp = "$model.download"
try {
    Invoke-WebRequest 'https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_tiny.onnx' -OutFile $temp
    if ((Get-FileHash -Algorithm SHA256 $temp).Hash -ne $sha256) {
        throw 'Person detector download has the wrong SHA-256.'
    }
    Move-Item $temp $model -Force
} finally {
    if (Test-Path $temp) { Remove-Item $temp }
}
