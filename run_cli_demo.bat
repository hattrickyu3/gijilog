@echo off
chcp 65001 >nul
setlocal
cd /d "%~dp0"

set "CLI=target\release\haas-cli.exe"
set "MODEL=models\haas-ja-ternary.safetensors"

if not exist "%CLI%" (
  echo [エラー] %CLI% が見つかりません。
  echo 先に PowerShell で次を実行してビルドしてください:
  echo   cargo build --release -p haas-cli
  pause
  exit /b 1
)

if not exist "%MODEL%" (
  echo [エラー] モデルファイルが見つかりません: %MODEL%
  echo 先に次を実行してモデルを取得してください:
  echo   python scripts\download_model.py
  pause
  exit /b 1
)

if not exist "samples\fleurs_ja_test_01.wav" (
  echo サンプル音声を取得しています...
  python scripts\download_samples.py
)

echo === Haas-ja v1.5 三値版 文字起こしデモ (threads=8) ===
"%CLI%" --model "%MODEL%" --threads 8 samples\fleurs_ja_test_01.wav samples\fleurs_ja_test_02.wav samples\fleurs_ja_test_03.wav
echo.
pause
