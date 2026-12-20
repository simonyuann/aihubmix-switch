# AIHub Switch

[English](README.md) · [简体中文](README_ZH.md) · [繁體中文](README_ZH-TW.md) · [日本語](README_JA.md) · [한국어](README_KO.md) · **Türkçe** · [Русский](README_RU.md) · [Deutsch](README_DE.md) · [Değişiklikler](CHANGELOG.md)

AIHub Switch, AIHub hesaplarını, model gruplarını ve Codex ile Claude Desktop gibi yerel araçları yöneten bir masaüstü uygulamasıdır.

## Kurulum

[Windows · macOS · Linux](https://github.com/simonyuann/aihubmix-switch/releases/latest) · [1.3.0](docs/releases/v1.3.0.md)

Windows x64 için kurulum dosyasını, macOS 12 ve üzeri için Mac’inize uygun arm64 veya x64 disk görüntüsünü, Linux x64 için DEB veya AppImage paketini seçin. Dosyayı `SHA256SUMS.txt` ile doğrulayın. Aynı sürümün deneme derlemesini kullanıyorsanız uygulamayı kapatıp kararlı sürümü elle kurun.

## Araç bağlama

Oturum açın, ana sayfada aracı seçin ve bir model grubu ekleyin. Kullanılabilir bir API anahtarı seçip grubu uygulayın. İstemci bulunamazsa program dosyasını seçin. Değişiklikten sonra istemciyi yeniden açın. Codex’te model seçiciyi veya `/model` komutunu kullanın.

## Ayarlar ve veriler

Program yollarını Ayarlar → İstemciler bölümünde yönetin. Diğer sağlayıcıları Gelişmiş bölümünde ayrıca etkinleştirebilirsiniz. Yönlendirme durumu bilgisayarınızdaki bağlantıyı gösterir. Cüzdan bakiyesi ile API anahtarı kotası ayrı hesaplanır. Taşımadan önce `~/.aihubmix-switch/` dizinini yedekleyin ve anahtarlarınızı gizli tutun.

## Kaynaktan derleme

Node.js 24, pnpm 10.12.3, Rust 1.95 ve Tauri sistem bağımlılıklarını kullanın. Windows için .NET Framework derleyicisi, macOS için Xcode komut satırı araçları da gerekir. Uygulama, MIT lisanslı CC Switch’i temel alır.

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
