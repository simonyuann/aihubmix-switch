# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · **日本語** · [한국어](README_KO.md) · [Türkçe](README_TR.md) · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [変更履歴](CHANGELOG.md)

AIHub Switch は、AIHub アカウント、モデルグループ、Codex や Claude Desktop などのローカルツールを管理するデスクトップアプリです。

## インストール

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Windows x64 ではインストーラー、macOS 12 以降では Mac に合う arm64 または x64 のディスクイメージ、Linux x64 では DEB または AppImage を選びます。`SHA256SUMS.txt` でファイルを照合してください。同じバージョンのテスト版を使用中の場合は終了してから正式版を手動でインストールします。

## ツールの接続

ログインしてホームでツールを選び、モデルグループを追加します。利用可能な API キーを選んでグループを適用します。クライアントが見つからない場合は実行ファイルを選択してください。切り替えたらクライアントを再起動します。Codex ではモデル選択メニューまたは `/model` を使います。

## 設定とデータ

プログラムのパスは「設定 → クライアント」で管理します。「詳細設定」ではほかのプロバイダーも有効にできます。ルートの状態はローカルの接続を示します。ウォレット残高と API キーの上限は別に管理されます。移行前に `~/.aihubmix-switch/` をバックアップし、キーは安全に保管してください。

## ソースからのビルド

Node.js 24、pnpm 10.12.3、Rust 1.95 と Tauri のシステム依存パッケージが必要です。Windows では .NET Framework コンパイラ、macOS では Xcode コマンドラインツールも必要です。本アプリは MIT ライセンスの CC Switch をベースにしています。

```sh
pnpm install --frozen-lockfile
pnpm typecheck
pnpm test:unit
pnpm dev
```

```sh
pnpm build:renderer
cargo fmt --manifest-path src-tauri/Cargo.toml --check
cargo test --manifest-path src-tauri/Cargo.toml --locked
pnpm build:desktop
```

[my-cc](https://github.com/simonyuann/my-cc) · [MIT](LICENSE) · [THIRD_PARTY_NOTICES](THIRD_PARTY_NOTICES.md)
