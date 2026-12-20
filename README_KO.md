# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · **한국어** · [Türkçe](README_TR.md) · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [변경 내역](CHANGELOG.md)

AIHub Switch는 AIHub 계정과 모델 그룹, Codex 및 Claude Desktop 같은 로컬 도구를 관리하는 데스크톱 앱입니다.

## 설치

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Windows x64에서는 설치 프로그램을, macOS 12 이상에서는 Mac에 맞는 arm64 또는 x64 디스크 이미지를 선택하세요. Linux x64에서는 DEB 또는 AppImage를 사용할 수 있습니다. `SHA256SUMS.txt`로 파일을 확인하세요. 같은 버전의 테스트 빌드를 사용 중이면 앱을 종료하고 정식 버전을 직접 설치하세요.

## 도구 연결

로그인한 뒤 홈에서 도구를 선택하고 모델 그룹을 추가하세요. 사용 가능한 API 키를 선택하고 그룹을 적용하세요. 클라이언트를 찾지 못하면 실행 파일을 직접 선택하세요. 전환 후 클라이언트를 다시 여세요. Codex에서는 모델 선택기 또는 `/model`을 사용하세요.

## 설정 및 데이터

프로그램 경로는 설정 → 클라이언트에서 관리합니다. 고급 설정에서 다른 공급자를 별도로 활성화할 수 있습니다. 라우팅 상태는 내 컴퓨터의 연결을 표시합니다. 지갑 잔액과 API 키 한도는 별도로 계산됩니다. 이전하기 전에 `~/.aihubmix-switch/`를 백업하고 API 키를 안전하게 보관하세요.

## 소스에서 빌드

Node.js 24, pnpm 10.12.3, Rust 1.95 및 Tauri 시스템 종속성이 필요합니다. Windows에서는 .NET Framework 컴파일러, macOS에서는 Xcode 명령줄 도구도 필요합니다. 이 앱은 MIT 라이선스의 CC Switch를 기반으로 합니다.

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
