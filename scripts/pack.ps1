# Yorimichi for VRChat の Velopack パッケージ (Setup.exe と更新用 nupkg) を作成する。
# 使い方: pwsh scripts/pack.ps1
# 必要: Rust, Node.js + pnpm, vpk (dotnet tool install -g vpk --version <velopack crate の版>),
#       cargo-about (cargo install cargo-about --locked --features cli)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

# cargo は with-target.mjs 経由で動かす (ビルド出力を Dropbox の外に置くため)。
# バージョンは workspace.package.version、出力先は target_directory から取る。
$meta = node scripts/with-target.mjs cargo metadata --no-deps --format-version 1 | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw "cargo metadata に失敗しました (exit $LASTEXITCODE)" }
$version = $meta.packages | Where-Object { $_.name -eq 'yorimichi' } | Select-Object -ExpandProperty version
if (-not $version) { throw 'yorimichi パッケージのバージョンを取得できませんでした' }
$targetDir = $meta.target_directory

# 版の元は Cargo.toml (workspace.package.version)。tauri.conf.json には書かず、Tauri はそれを使う。
# package.json だけは手で合わせるので、ずれていたら止める
$pkgVersion = (Get-Content (Join-Path $root 'package.json') -Raw | ConvertFrom-Json).version
if ($pkgVersion -ne $version) {
    throw "package.json の版 ($pkgVersion) が Cargo.toml の版 ($version) と違います"
}

# vpk の版は、アプリに入る velopack crate の版 (Cargo.lock) と揃える
$lock = Get-Content (Join-Path $root 'Cargo.lock') -Raw
if ($lock -notmatch '(?m)^name = "velopack"\r?\nversion = "([^"]+)"') { throw 'Cargo.lock に velopack の版が見つかりません' }
$crateVpk = $Matches[1]
$vpkHelp = (vpk --help | Out-String)
if ($vpkHelp -notmatch 'Velopack CLI (\S+)') { throw 'vpk の版を読めませんでした。vpk が入っているか確かめてください' }
if ($Matches[1] -ne $crateVpk) {
    throw "vpk の版 ($($Matches[1])) が velopack crate の版 ($crateVpk) と違います。dotnet tool update -g vpk --version $crateVpk で揃えてください"
}

# Velopack は既存と同じか古いバージョンを作り直さないので、先に分かりやすく止める
if (Test-Path (Join-Path $root "releases\Yorimichi-$version-full.nupkg")) {
    throw "releases\ に $version が既にあります。Cargo.toml と package.json のバージョンを上げてください"
}

# フロントエンドを埋め込んだ exe をビルド (インストーラーは Tauri ではなく Velopack で作る)
pnpm tauri build --no-bundle
if ($LASTEXITCODE -ne 0) { throw "tauri build に失敗しました (exit $LASTEXITCODE)" }

# 配布物は exe 1 つだけなので、ビルド出力の中間ファイルを含めないよう専用フォルダに置く
$stage = Join-Path $targetDir 'pack'
Remove-Item -Recurse -Force $stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $targetDir 'release\yorimichi.exe') $stage

# 含まれるライブラリのライセンスの一覧を、exe と同じフォルダに入れる
node scripts/licenses.mjs (Join-Path $stage 'THIRD-PARTY-LICENSES.html')
if ($LASTEXITCODE -ne 0) { throw "ライセンスの一覧の作成に失敗しました (exit $LASTEXITCODE)" }

# 配布するファイルに、この PC のユーザー名入りのパス (C:\Users\<名前>) が残っていないかを確かめる
foreach ($f in Get-ChildItem $stage -File) {
    $bytes = [IO.File]::ReadAllBytes($f.FullName)
    foreach ($enc in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
        $text = $enc.GetString($bytes)
        foreach ($needle in "Users\$env:USERNAME\", "Users/$env:USERNAME/") {
            if ($text.Contains($needle, [StringComparison]::OrdinalIgnoreCase)) {
                throw "$($f.Name) にユーザー名入りのパスが残っています。scripts/with-target.mjs を通してビルドしたか確かめてください"
            }
        }
    }
}

vpk pack `
    --packId Yorimichi `
    --packVersion $version `
    --packTitle "Yorimichi for VRChat" `
    --packAuthors khlizard `
    --runtime win-x64 `
    --framework webview2 `
    --packDir $stage `
    --mainExe yorimichi.exe `
    --icon (Join-Path $root 'src-tauri\icons\icon.ico') `
    --outputDir (Join-Path $root 'releases')
if ($LASTEXITCODE -ne 0) { throw "vpk pack に失敗しました (exit $LASTEXITCODE)" }

Write-Host "作成しました: releases\ (Yorimichi-win-Setup.exe ほか)"
