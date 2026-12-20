# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · **繁體中文** · [日本語](README_JA.md) · [한국어](README_KO.md) · [Türkçe](README_TR.md) · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [更新記錄](CHANGELOG.md)

AIHub Switch 是管理 AIHub 帳號、模型群組與本機工具的桌面應用程式，支援 Codex、Claude Desktop 等應用程式。

## 安裝

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Windows x64 請選安裝程式。macOS 12 以上請依 Mac 的晶片選擇 arm64 或 x64 磁碟映像檔。Linux x64 提供 DEB 和 AppImage。下載後用 `SHA256SUMS.txt` 核對檔案。若已安裝相同版本的測試版，請先結束程式再手動安裝正式版。

## 連接工具

登入後在首頁選取工具，新增模型群組，選擇可用的 API 金鑰並套用群組。若找不到用戶端，請手動選取程式檔案。切換後請重新開啟用戶端。Codex 可用模型選擇器或 `/model` 切換模型。

## 設定與資料

在「設定 → 用戶端」管理程式路徑。在「進階」中可另行啟用其他供應商。路由狀態顯示電腦上的本機連線。錢包餘額與 API 金鑰額度分開計算。移轉前請備份 `~/.aihubmix-switch/`，並妥善保管金鑰。

## 從原始碼建置

請使用 Node.js 24、pnpm 10.12.3、Rust 1.95 及 Tauri 系統相依套件。Windows 還需要 .NET Framework 編譯器，macOS 需要 Xcode 命令列工具。此程式以採用 MIT 授權的 CC Switch 為基礎。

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
