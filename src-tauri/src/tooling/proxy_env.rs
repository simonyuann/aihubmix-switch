//! Translate the configured proxy into child-process environment variables.
//! A child can have a different NO_PROXY policy and SOCKS capability from the
//! in-process HTTP client. Never change the parent process environment.

/// Node-based tools use HTTP(S) only. Preserve an existing bypass list.
pub(crate) fn apply_global_proxy_env(cmd: &mut std::process::Command) {
    let Some(url) = crate::proxy::http_client::get_current_proxy_url() else {
        return;
    };
    cmd.envs(global_proxy_env(&url, false, |key| {
        std::env::var_os(key).is_some()
    }));
}

/// 全局代理对应的子进程环境变量。`socks` 为 false 时只传 http(s)；为 true 时也传 SOCKS5
/// （给 Go 写的 agy：Go 的 socks5 本来就把域名交给代理解析，`socks5h` 改写成 `socks5`）。
pub(crate) fn global_proxy_env(
    url: &str,
    socks: bool,
    is_set: impl Fn(&str) -> bool,
) -> Vec<(&'static str, String)> {
    let url = url.trim();
    let scheme = url::Url::parse(url)
        .map(|parsed| parsed.scheme().to_string())
        .unwrap_or_default();
    let url = match scheme.as_str() {
        "http" | "https" => url.to_string(),
        "socks5" if socks => url.to_string(),
        "socks5h" if socks => format!("socks5{}", &url["socks5h".len()..]),
        _ => return Vec::new(),
    };
    let mut vars: Vec<(&'static str, String)> =
        ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"]
            .into_iter()
            .map(|key| (key, url.clone()))
            .collect();
    // 用户自己设了 NO_PROXY 就沿用，没设才补上本机地址
    if !is_set("NO_PROXY") && !is_set("no_proxy") {
        for key in ["NO_PROXY", "no_proxy"] {
            vars.push((key, "localhost,127.0.0.1,::1".to_string()));
        }
    }
    vars
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proxy_environment_matches_child_capabilities_and_keeps_user_bypass() {
        let vars = global_proxy_env("http://127.0.0.1:7890", false, |_| false);
        for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
            assert!(
                vars.contains(&(key, "http://127.0.0.1:7890".to_string())),
                "{key}"
            );
        }
        assert!(vars.contains(&("NO_PROXY", "localhost,127.0.0.1,::1".to_string())));

        // 用户的 NO_PROXY 不覆盖
        let vars = global_proxy_env("https://proxy.example.com:8443", false, |key| {
            key == "no_proxy"
        });
        assert!(vars
            .iter()
            .all(|(key, _)| !key.eq_ignore_ascii_case("NO_PROXY")));
        assert_eq!(vars.len(), 4);

        // Claude Code 不支持 SOCKS，不传
        assert!(global_proxy_env("socks5://127.0.0.1:1080", false, |_| false).is_empty());
        assert!(global_proxy_env("not a url", false, |_| false).is_empty());

        // agy（Go）支持 SOCKS5，socks5h 改写成 Go 认的 socks5
        let vars = global_proxy_env("socks5h://127.0.0.1:1080", true, |_| false);
        assert!(vars.contains(&("HTTPS_PROXY", "socks5://127.0.0.1:1080".to_string())));
        let vars = global_proxy_env("socks5://127.0.0.1:1080", true, |_| false);
        assert!(vars.contains(&("http_proxy", "socks5://127.0.0.1:1080".to_string())));
        assert!(global_proxy_env("not a url", true, |_| false).is_empty());
    }
}
