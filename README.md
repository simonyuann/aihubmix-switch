# AIHub Switch

**English** · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · [한국어](README_KO.md) · [Türkçe](README_TR.md) · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [Release notes](CHANGELOG.md)

AIHub Switch is a desktop app for managing AIHub accounts, model groups and local tools such as Codex and Claude Desktop.

## Install

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Choose the Windows x64 setup program, the macOS 12+ disk image for your Mac (arm64 or x64), or a Linux x64 DEB or AppImage. Verify the file against `SHA256SUMS.txt`. If you already have a preview with the same version number, quit the app and install the stable build manually.

## Connect a tool

Sign in, select a tool on the home page and add a model group. Choose an available API key and apply the group. If the app cannot find your client, select the program file. Reopen the client after a switch. In Codex, use the model picker or `/model`.

## Settings and data

Client paths are under Settings → Clients. You can enable other providers separately under Advanced. The local route indicator tracks the connection on your computer. Wallet balances and API key quotas are separate. Back up `~/.aihubmix-switch/` before migrating and keep your API keys private.

## Build from source

Use Node.js 24, pnpm 10.12.3, Rust 1.95 and the Tauri system dependencies. Desktop builds also need the .NET Framework compiler on Windows or Xcode command line tools on macOS. The desktop app uses the CC Switch codebase under the MIT license.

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
