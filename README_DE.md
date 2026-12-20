# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · [한국어](README_KO.md) · [Türkçe](README_TR.md) · [Русский](README_RU.md) · **Deutsch** · [Änderungen](CHANGELOG.md)

AIHub Switch ist eine Desktop-App für AIHub-Konten, Modellgruppen und lokale Programme wie Codex und Claude Desktop.

## Installation

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Wähle das Installationsprogramm für Windows x64, das passende Image für macOS ab Version 12 (arm64 oder x64) oder ein DEB-Paket bzw. AppImage für Linux x64. Prüfe den Download mit `SHA256SUMS.txt`. Beende eine Vorabversion mit derselben Versionsnummer und installiere die stabile Version manuell.

## Ein Werkzeug verbinden

Melde dich an, wähle auf der Startseite ein Werkzeug und füge eine Modellgruppe hinzu. Wähle einen verfügbaren API-Schlüssel und aktiviere die Gruppe. Falls die App den Client nicht findet, wähle die Programmdatei aus. Öffne den Client nach dem Wechsel erneut. Verwende in Codex die Modellauswahl oder `/model`.

## Einstellungen und Daten

Programmpfade findest du unter Einstellungen → Clients. Weitere Anbieter lassen sich unter Erweitert separat aktivieren. Der Routenstatus zeigt die lokale Verbindung an. Guthaben und das Kontingent des API-Schlüssels werden getrennt erfasst. Sichere vor einem Umzug `~/.aihubmix-switch/` und schütze deine Schlüssel.

## Aus dem Quellcode bauen

Du benötigst Node.js 24, pnpm 10.12.3, Rust 1.95 und die Systemabhängigkeiten von Tauri. Für Windows brauchst du außerdem den .NET Framework-Compiler, für macOS die Xcode-Kommandozeilenwerkzeuge. Die App basiert auf CC Switch unter der MIT-Lizenz.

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
