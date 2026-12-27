@echo off
chcp 65001 >nul
setlocal

echo ============================================================
echo  Visual Studio 2022 Build Tools (C++ デスクトップ開発 + Windows SDK)
echo  をインストールします（自動再起動は無効 / --norestart）。
echo  管理者権限の確認画面（UAC）が出たら「はい」を押してください。
echo ============================================================
echo.

winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --accept-source-agreements --accept-package-agreements --override "--wait --passive --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"

if errorlevel 1 (
  echo.
  echo [エラー] インストールが終了コード %errorlevel% で終了しました。
  pause
  exit /b %errorlevel%
)

echo.
echo インストールが完了しました。
echo 完了後、再起動を求められた場合は作業を保存してから手動で再起動してください。
pause
