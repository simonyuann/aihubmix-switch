# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · [한국어](README_KO.md) · [Türkçe](README_TR.md) · **Русский** · [Deutsch](README_DE.md) · [История изменений](CHANGELOG.md)

AIHub Switch — настольное приложение для управления учётными записями AIHub, группами моделей и локальными инструментами, включая Codex и Claude Desktop.

## Установка

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Для Windows x64 выберите установщик, для macOS 12 и новее — образ диска arm64 или x64 в зависимости от процессора Mac. Для Linux x64 доступны DEB и AppImage. Сверьте файл с `SHA256SUMS.txt`. Если установлена тестовая сборка той же версии, закройте приложение и установите стабильную сборку вручную.

## Подключение инструмента

Войдите в аккаунт, выберите инструмент на главной странице и добавьте группу моделей. Выберите доступный ключ API и примените группу. Если клиент не найден, укажите исполняемый файл. После переключения заново откройте клиент. В Codex используйте меню моделей или `/model`.

## Настройки и данные

Пути к программам задаются в разделе «Настройки → Клиенты». В дополнительных настройках можно отдельно включить других поставщиков. Состояние маршрута показывает локальное подключение. Баланс кошелька и квота ключа API учитываются отдельно. Перед переносом сохраните копию `~/.aihubmix-switch/` и держите ключи в секрете.

## Сборка из исходного кода

Потребуются Node.js 24, pnpm 10.12.3, Rust 1.95 и системные зависимости Tauri. Для Windows также нужен компилятор .NET Framework, для macOS — инструменты командной строки Xcode. В основе приложения лежит CC Switch с лицензией MIT.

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
