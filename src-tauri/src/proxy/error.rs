use axum::{
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde_json::json;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ProxyError {
    #[error("请求体超过大小上限: {0} 字节")]
    RequestBodyTooLarge(usize),

    #[error("请求可能已送达，自动重试已停止，请先确认结果")]
    DeliveryUnknown,
    #[error("上游响应体超过大小上限: {0} 字节")]
    ResponseBodyTooLarge(usize),

    #[error("服务器已在运行")]
    AlreadyRunning,

    #[error("服务器未运行")]
    NotRunning,

    #[error("地址绑定失败: {0}")]
    BindFailed(String),

    #[error("停止超时")]
    StopTimeout,

    #[error("停止失败: {0}")]
    StopFailed(String),

    #[error("请求转发失败: {0}")]
    ForwardFailed(String),

    #[error("无可用的Provider")]
    NoAvailableProvider,

    #[error("所有供应商已熔断，无可用渠道")]
    AllProvidersCircuitOpen,

    #[error("未配置供应商")]
    NoProvidersConfigured,

    #[error("上游错误 (状态码 {status}): {body:?}")]
    UpstreamError { status: u16, body: Option<String> },

    #[error("超过最大重试次数")]
    MaxRetriesExceeded,

    #[error("数据库错误: {0}")]
    DatabaseError(String),

    #[error("配置错误: {0}")]
    ConfigError(String),

    #[error("格式转换错误: {0}")]
    TransformError(String),

    #[error("无效的请求: {0}")]
    InvalidRequest(String),

    #[error("超时: {0}")]
    Timeout(String),

    /// 认证错误
    #[error("认证失败: {0}")]
    AuthError(String),

    /// Local pre-exhaustion policy, never an upstream usage-limit response.
    #[error("Codex 官方额度保护 (quota protection): {0}")]
    CodexQuotaProtection(String),

    /// 「暂停使用官方登录」开着：Codex 不带官方登录，官方请求在本地拒绝。
    #[error("已暂停使用 Codex 官方登录，官方请求不会发出。请在模型菜单换成第三方模型；官方额度恢复后，在 CC Switch 的 Codex 页面点「恢复官方登录」，然后重启 Codex。 (The Codex official login is paused, so official requests are not sent. Pick a third-party model in the model menu; once the official quota is back, click \"Resume official login\" on the Codex page in CC Switch, then restart Codex.)")]
    CodexOfficialLoginPaused,

    #[error("内部错误: {0}")]
    Internal(String),
}

impl ProxyError {
    /// 日志保留上游原始值，包括无效状态码。各响应入口单独选择 HTTP 回退值。
    pub(super) fn raw_status(&self) -> u16 {
        match self {
            Self::UpstreamError { status, .. } => *status,
            Self::ConfigError(_) | Self::InvalidRequest(_) => 400,
            Self::AuthError(_) => 401,
            Self::CodexQuotaProtection(_) | Self::CodexOfficialLoginPaused => 403,
            Self::AlreadyRunning => 409,
            Self::RequestBodyTooLarge(_) => 413,
            Self::TransformError(_) => 422,
            Self::BindFailed(_)
            | Self::StopTimeout
            | Self::StopFailed(_)
            | Self::DatabaseError(_)
            | Self::Internal(_) => 500,
            Self::DeliveryUnknown | Self::ForwardFailed(_) | Self::ResponseBodyTooLarge(_) => 502,
            Self::NotRunning
            | Self::NoAvailableProvider
            | Self::AllProvidersCircuitOpen
            | Self::NoProvidersConfigured
            | Self::MaxRetriesExceeded => 503,
            Self::Timeout(_) => 504,
        }
    }
}

impl IntoResponse for ProxyError {
    fn into_response(self) -> Response {
        // 普通响应对无效上游状态码返回 502，Codex 转发错误入口保留 500。
        let status = StatusCode::from_u16(self.raw_status()).unwrap_or(StatusCode::BAD_GATEWAY);
        let body = match &self {
            Self::UpstreamError {
                body: Some(body), ..
            } => serde_json::from_str::<serde_json::Value>(body)
                .unwrap_or_else(|_| json!({"error": {"message": body, "type": "upstream_error"}})),
            Self::UpstreamError { status, body: None } => json!({
                "error": {
                    "message": format!("Upstream error (status {status})"),
                    "type": "upstream_error",
                }
            }),
            _ => json!({"error": {"message": self.to_string(), "type": "proxy_error"}}),
        };

        (status, Json(body)).into_response()
    }
}

/// 错误分类
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCategory {
    /// 可重试错误（网络问题、5xx）
    Retryable, // 网络超时、5xx 错误
    /// 不可重试错误（4xx、认证失败）
    NonRetryable, // 认证失败、参数错误、4xx 错误
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn proxy_error_response_preserves_body_contracts() {
        use http_body_util::BodyExt;

        let local = ProxyError::Timeout("slow".into());
        let message = local.to_string();
        let cases = [
            (
                local,
                json!({"error": {"type": "proxy_error", "message": message}}),
            ),
            (
                ProxyError::UpstreamError {
                    status: 503,
                    body: Some("busy".into()),
                },
                json!({"error": {"type": "upstream_error", "message": "busy"}}),
            ),
            (
                ProxyError::UpstreamError {
                    status: 0,
                    body: None,
                },
                json!({"error": {"type": "upstream_error", "message": "Upstream error (status 0)"}}),
            ),
            (
                ProxyError::UpstreamError {
                    status: 429,
                    body: Some("null".into()),
                },
                json!(null),
            ),
        ];
        for (error, expected) in cases {
            let body = error.into_response().into_body().collect().await.unwrap();
            let actual: serde_json::Value = serde_json::from_slice(&body.to_bytes()).unwrap();
            assert_eq!(actual, expected);
        }
    }
}
