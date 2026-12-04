# CSMY 下载站更新源

## 社区插件镜像

`sync_plugin_market.py` 在 NAS 上同步社区插件快照，逐项验证 Git 树和大小，再以原子方式更新 `latest.json`。新版客户端通过 `https://dl.csmy.fun/files/manual/aihub-plugin-market/` 获取插件，旧版继续使用同一路径的 23457 端口。同步脚本负责访问上游。运行示例：

```sh
python3 sync_plugin_market.py /srv/hdd/download-station/data/persistent/manual/aihub-plugin-market
```

NAS 的 `simon` 用户定时任务每天 04:17 执行 `/srv/hdd/download-station/aihub-plugin-market/sync_plugin_market.py`，日志写入同目录的 `sync.log`；同步失败时保留上一版。发布客户端前应确认公网目录、完整快照及 Windows 安装均通过验证。插件库约 375 MiB 下载、509 MiB 解压；旧版用户需要重新启用市场以切换本地来源。历史快照不会自动删除，需按需检查磁盘使用情况。

桌面端按需安装使用标准 HTTPS 端口的 `packages/npm-v1/<revision>/`。同一快照的每个插件有一份 npm 元数据和一个带 SHA-512 校验的安装包。同步时将 `sync_plugin_market.py`、`package_plugins.py` 和 `native_plugin_registry.py` 放在同一目录。已有单包可用 `python3 native_plugin_registry.py <packages目录>` 补齐，确认新版本目录完整后再同步对外的 `packages/latest.json`。AIHub 启动的 Windows 和 macOS 桌面进程使用私有 npm 和桌面应用自带的 Node.js。

## 2026-10-27 下载站改版后的入口

当前下载站已独立改版，实际部署源码位于 `/srv/hdd/download-station`。**不要直接应用下方历史部署补丁或覆盖现有 Dockerfile / Compose / 服务端文件**，应在当前下载站源码上合并必要改动，保留应用管理与同步功能。

AIhubMix 的受管应用 ID 为 `gh-2dfe2a292f49bc85`，入口为 `https://dl.csmy.fun:23457/?github=gh-2dfe2a292f49bc85`。客户端与发布清单使用 `/github-updates/gh-2dfe2a292f49bc85/latest-v2.json`，更新包使用同前缀下的 `v<版本>/<文件名>`。新接口复用原有经过校验的发布存储，只改写下载 URL，保留签名和版本绑定。

已安装 1.1.x 客户端的 `/updates/aihubmix-switch/latest-v2.json` 是新清单的兼容入口；1.0.x 的 `latest.json` 继续隔离。主页下载列表读取该应用的 sources/state，只展示其选中的平台和资产；主页快捷入口和浏览链接指向该应用，可附加 `&platform=windows` 或 `macos`。客户端配置已修改，下次打包生效，本次不发布客户端版本。

当前认证与同步任务以线上 Compose 为准；下文凭据路径和 release-sync 操作仅适用于历史部署。

## 历史部署说明

这些文件运行在现有下载站 `/srv/hdd/download-station`，不需要客户端访问 GitHub。只从正式 Release 同步，SHA256 全部通过且对应版本要求的更新格式、清单版本、包地址与签名文件一致后才切换 `data/current`。客户端继续使用固定公钥验证签名及版本。

部署时先备份现有 `server.py`、`sync_release.py`、`Dockerfile`，再应用 `integration.patch`，将本目录 `sync_release.py`、`update_feed.py` 复制到下载站根目录。将下载站 `package-source.py` 的源码文件列表加入 `update_feed.py`，重新生成公开源码包，然后 `docker compose up -d --build`。原服务的数据目录、持久化文件和凭据无需改动。

`/updates/aihubmix-switch/latest-v2.json` 返回当前完整的 1.1.0+ 重构版清单（沿用已有路径名）；旧 `/updates/aihubmix-switch/latest.json` 只返回已经校验入库的最高 1.0.x 版本（缺失时为 404，绝不回退到 1.1.0+）。`/updates/aihubmix-switch/v<版本>/<文件名>` 返回相应签名包，均直接读取本地磁盘，不代理上游。一般旧版本目录保留 7 天；最高已验证 1.0.x 快照及其包永久豁免清理，公开目录仍只展示当前版本。服务器启动后同步一次，以补齐已有 Release 的清单和签名；同步失败保持上一个完整版本。

未配置认证时，同步器先读取不消耗 API 配额的 `<repo>/releases/latest` 重定向（必要时退回 `releases.atom`）得到最新正式版本，再按该 tag 下载公开的 `SHA256SUMS.txt` 和版本对应清单（1.0.x 为 `latest.json`，1.1.0+ 为 `latest-v2.json`）组装清单并校验。`api.github.com` 仅在两者都失败时兜底。配置 `GITHUB_TOKEN` 后直接通过认证 API 读取最新正式 Release，并通过该仓库的 Release Assets API 下载附件，支持私有仓库；不再尝试公开页面。预发布和草稿会被拒绝。单个资产若被代理截断或校验失败，会在同一次运行内重新下载（最多 3 次），不必等下一个轮询周期；`Content-Length` 与实际字节数不符时直接判定为截断。

## 私有仓库认证

创建 Fine-grained personal access token，仅选择 `simonyuann/aihubmix-switch`，授予 `Contents: Read-only`。将 `GITHUB_TOKEN=<生成的值>` 保存在服务器 `/srv/hdd/download-station/.secrets/github-release.env`，目录权限 0700、文件权限 0600。仅在 `compose.yaml` 的 `release-sync` 服务增加 `env_file: .secrets/github-release.env`，不要给公开下载服务注入该凭据。将 `.secrets` 加入 `.dockerignore`；凭据文件不得加入仓库或公开源码包。

更新同步器后运行 `docker compose build release-sync`，再运行 `docker compose up -d --no-deps --force-recreate release-sync`。单纯 `restart` 不会加载新的环境变量。后续轮换 Token 时替换凭据文件并重新创建该服务即可。

认证头只发送给该仓库的 Release API；附件请求使用 `Accept: application/octet-stream`。GitHub 跳转至签名文件存储地址时移除认证头，拒绝 HTTP 降级。认证或下载失败保持已验证的当前版本，错误信息不包含 Token。客户端及 DL 公网下载仍使用下载站的本地文件，不需要 GitHub 凭据。

本地回归：`python3 -m unittest discover -s deploy/download-station -p 'test_*.py'`。测试覆盖校验失败不切换、异常清单不切换、版本切换后旧包可下载、保留期限、目录限制及手工持久化文件保留。

## macOS 11 兼容通道切换

必须先部署本目录的新版 feed 路由与清理逻辑，再发布 1.1.0。1.1.0+ 客户端改用 `latest-v2.json`，服务 origin、公钥及签名包 URL 规则均不变。旧版客户端无法识别最低系统版本，不能通过增加清单字段来阻止 macOS 11 安装 1.1.0+，因此旧静态路径明确冻结在兼容的 1.0.x。此策略同时让其他平台 1.0.x 客户端继续留在旧通道；首次升级至重构版需手动下载安装，macOS 用户先确认系统为 12.0+。

部署前确认当前已验证的 1.0.x 快照含 `updater.json`、原始清单、签名和六种包；同步器按已验证快照选取最高 1.0.x，清理保留该目录。若镜像尚无此快照，应先从已发布的 1.0.x 用相同 `sync_once` 校验流程导入；不得复制一份未验证清单充作兼容源。未完成引导时旧路径安全返回 404，不允许重定向到 GitHub latest 或重构版。`node scripts/verify-mirror.mjs <版本>` 检查四种重构版更新格式的签名，并要求旧路径返回 1.0.x 或 404。发布前部署并核验路由，再由完整 Release 触发自动同步。

1.1.0+ 当前仅要求 macOS arm64 / x64 App 更新归档、Windows x64 NSIS 与便携版四种格式和各自签名，并保留两种 macOS DMG；不等待 Linux。1.0.x 兼容快照仍要求原六种格式全部有效。缺失任何本轮必需格式或签名时保持原 current。

### OpenAI 公开插件目录

AiHub 使用同一个目录展示可安装的社区插件、兼容 API Key 的 OpenAI 插件和已验证的 GitHub 插件。下载站为 OpenAI 插件生成 `openai/<revision>/<name>.tar.gz` 单包及 `openai/npm-v1/<revision>/` 原生安装入口。客户端校验单包的 SHA-256、文件大小和内置 Git 树。仅供 ChatGPT 托管安装的条目不加入。Figma、Canva 等远程服务需要服务商账号授权。

`sync_openai_catalog.py <openai/plugins 本地检出目录>` 从该检出的 HEAD 生成版本快照。GitHub 工作流每周检查上游并提出更新 PR，合并并打包后进入下一版客户端。

NAS 每日同步 `main` 当前固定的 OpenAI 提交，校验归档后生成单插件安装包。将 `sync_plugin_market.py`、`package_plugins.py` 和 `native_plugin_registry.py` 放在同一脚本目录。历史提交继续可供旧客户端使用。手动同步命令如下。

```sh
python3 sync_plugin_market.py --openai /srv/hdd/download-station/data/persistent/manual/aihub-plugin-market
```
