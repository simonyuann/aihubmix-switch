//! AIHub 服务地址。生成配置用当前地址，识别旧配置时保留旧端口的精确拼写。
//! 自定义中转地址的规范化不代表它属于本平台。

use url::Url;

// concat! 需要字面量。由同一组值在编译期生成地址，不从用户配置或账号状态推断。
macro_rules! service_urls {
    ($host:literal, $legacy_port:literal, $v1:literal) => {
        pub(crate) const HOST: &str = $host;
        pub(crate) const ORIGIN: &str = concat!("https://", $host);
        pub(crate) const ROOT: &str = concat!("https://", $host, "/");
        pub(crate) const V1: &str = concat!("https://", $host, $v1);
        pub(crate) const V1_PATH: &str = $v1;
        pub(crate) const LEGACY_PORT: u16 = $legacy_port;
        pub(super) const LEGACY_ORIGIN: &str = concat!("https://", $host, ":", $legacy_port);
        const LEGACY_V1: &str = concat!("https://", $host, ":", $legacy_port, $v1);
        const HTTPS_AUTHORITY: &str = concat!($host, ":443");
        const LEGACY_AUTHORITY: &str = concat!($host, ":", $legacy_port);
    };
}

service_urls!("csmy.fun", 23457, "/v1");

/// 产品策略在 URL 解析器规范化主机大小写和端口之前，先检查原始地址。
pub(crate) fn parse(raw: &str) -> Option<Url> {
    let authority = raw.split_once("://")?.1.split(['/', '?', '#']).next()?;
    if !matches!(authority, HOST | HTTPS_AUTHORITY | LEGACY_AUTHORITY) {
        return None;
    }
    parse_normalized(raw)
}

fn parse_normalized(raw: &str) -> Option<Url> {
    let url = Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || url.host_str() != Some(HOST)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !matches!(url.port(), None | Some(LEGACY_PORT))
    {
        return None;
    }
    Some(url)
}

/// 只检查路径和查询参数，主机、端口和凭据由各调用方单独验证。
pub(crate) fn has_plain_v1_path(url: &Url) -> bool {
    url.query().is_none() && url.path().trim_end_matches('/') == V1_PATH
}

/// 旧版 Codex 生图配置按解析后的地址识别。不能用这个宽松判断授权请求或迁移凭据。
pub(super) fn is_native_v1(raw: &str) -> bool {
    parse_normalized(raw)
        .as_ref()
        .is_some_and(has_plain_v1_path)
}

/// 原生配置升级仅忽略末尾斜杠，不能把用户自定义的等价拼写一起替换。
pub(super) fn is_literal_legacy_v1(raw: &str) -> bool {
    raw.trim_end_matches('/') == LEGACY_V1
}
