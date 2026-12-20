# AIHub Switch

[English](README.md) · **简体中文** · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · [한국어](README_KO.md) · [Türkçe](README_TR.md) · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [更新记录](CHANGELOG.md)

AIHub Switch 是管理 AIHub 账号、模型分组和本机工具的桌面客户端，支持 Codex、Claude Desktop 等应用。

## 安装

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Windows x64 请选择安装程序。macOS 12 及以上请选择与你的 Mac 匹配的 arm64 或 x64 磁盘映像。Linux x64 可选择 DEB 或 AppImage。下载后用 `SHA256SUMS.txt` 核对文件。已安装同版本内测包时，请退出客户端后手动覆盖安装。

## 连接工具

登录后在首页选择工具，添加模型分组，选择可用的 API Key 并应用分组。未识别到客户端时可手动选择程序文件。切换后请重新打开客户端。Codex 支持通过模型选择器或 `/model` 切换模型。

## 设置与数据

在「设置 → 客户端」管理程序路径。在「高级」中可单独启用其他供应商。路由状态反映电脑上的本地连接。钱包余额与 API Key 配额分别计算。迁移前请备份 `~/.aihubmix-switch/`，妥善保管个人密钥。

## 源码构建

使用 Node.js 24、pnpm 10.12.3、Rust 1.95 及 Tauri 系统依赖。Windows 还需要 .NET Framework 编译器，macOS 需要 Xcode 命令行工具。客户端基于 MIT 许可的 CC Switch 开发。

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
