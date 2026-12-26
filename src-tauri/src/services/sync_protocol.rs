//! Transport-agnostic sync protocol layer.
//!
//! Shared by WebDAV, S3, and future transports. Artifact set: `db.sql` + `skills.zip`.

use std::collections::BTreeMap;
use std::future::Future;
use std::process::Command;
use std::sync::OnceLock;

use chrono::Utc;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::services::skill::{skill_state_read_guard, skill_state_write_guard, SkillService};
use crate::services::sync_crypto;
use crate::settings::WebDavSyncStatus;

mod archive;
pub(super) mod transfer;

// ─── Protocol constants ──────────────────────────────────────

/// Wire-format identifier stored in remote manifests.
/// Retains historic "webdav" naming for backward compatibility with existing remotes.
pub(crate) const PROTOCOL_FORMAT: &str = "cc-switch-webdav-sync";
pub(crate) const PROTOCOL_VERSION: u32 = 2;
pub(crate) const DB_COMPAT_VERSION: u32 = 6;
pub(crate) const LEGACY_DB_COMPAT_VERSION: u32 = 5;
pub(crate) const REMOTE_DB_SQL: &str = "db.sql";
pub(crate) const REMOTE_SKILLS_ZIP: &str = "skills.zip";
pub(crate) const REMOTE_MANIFEST: &str = "manifest.json";
pub(crate) const MAX_DEVICE_NAME_LEN: usize = 64;
pub(crate) const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
// Both artifacts use the same cap. A valid transfer must fit the local importer.
const MAX_SYNC_ARTIFACT_BYTES: u64 = crate::database::backup::MAX_SQL_IMPORT_BYTES;

// ─── Sync operation lock ────────────────────────────────────

/// Serialize every snapshot upload/download across all transports.
///
/// WebDAV and S3 used to own separate mutexes, which allowed two transports to
/// restore the database and Skills SSOT concurrently. Keep the lock in this
/// transport-agnostic layer so future transports automatically share it too.
pub(crate) fn sync_mutex() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

pub(crate) async fn run_with_sync_lock<T, Fut>(operation: Fut) -> Result<T, AppError>
where
    Fut: Future<Output = Result<T, AppError>>,
{
    let _guard = sync_mutex().lock().await;
    operation.await
}

/// Tables whose changes make the remote configuration snapshot stale.
///
/// Keep this transport-agnostic so WebDAV and S3 cannot silently drift apart.
/// `model_pricing` is intentionally excluded while its local JSON sidecar is
/// the user-owned SSOT.
pub(crate) fn should_trigger_auto_sync_for_table(table: &str) -> bool {
    let normalized = table.trim().to_ascii_lowercase();
    matches!(
        normalized.as_str(),
        "providers"
            | "provider_endpoints"
            | "mcp_servers"
            | "prompts"
            | "skills"
            | "skill_repos"
            | "profiles"
            | "settings"
            | "proxy_config"
    )
}

// ─── Error helpers ───────────────────────────────────────────

pub(crate) fn localized(
    key: &'static str,
    zh: impl Into<String>,
    en: impl Into<String>,
) -> AppError {
    AppError::localized(key, zh, en)
}

pub(crate) fn io_context_localized(
    _key: &'static str,
    zh: impl Into<String>,
    en: impl Into<String>,
    source: std::io::Error,
) -> AppError {
    let zh_msg = zh.into();
    let en_msg = en.into();
    AppError::IoContext {
        context: format!("{zh_msg} ({en_msg})"),
        source,
    }
}

// ─── Cloud-data encryption helpers ───────────────────────────

/// Seal an artifact before upload when an encryption key is configured.
///
/// Returns `(bytes, content_type)`. Encrypted payloads are opaque binary
/// (`application/octet-stream`) because the ciphertext no longer matches the
/// artifact's natural format; when no key is set the plaintext and its
/// original content type pass through unchanged. Call this in every transport
/// upload path (WebDAV, S3, ...) so remote copies are encrypted uniformly.
pub(crate) fn encrypt_artifact_for_upload(
    plaintext: Vec<u8>,
    plaintext_content_type: &'static str,
    key: &str,
) -> Result<(Vec<u8>, &'static str), AppError> {
    let key = key.trim();
    if key.is_empty() {
        return Ok((plaintext, plaintext_content_type));
    }
    let sealed = sync_crypto::encrypt(&plaintext, key)
        .map_err(|e| AppError::Config(format!("Encryption failed: {e}")))?;
    Ok((sealed, "application/octet-stream"))
}

/// Open a downloaded artifact when it is encrypted.
///
/// Encrypted artifacts are detected by their header, so plaintext artifacts
/// from older/other clients are returned unchanged. An encrypted artifact
/// without a configured key is a hard error rather than a silent mismatch,
/// since the caller could not verify or apply it anyway.
fn decrypt_artifact_from_download(
    bytes: Vec<u8>,
    key: &str,
    artifact_name: &str,
) -> Result<Vec<u8>, AppError> {
    if !sync_crypto::is_encrypted(&bytes) {
        return Ok(bytes);
    }
    let key = key.trim();
    if key.is_empty() {
        return Err(localized(
            "sync.encryption.missing_key",
            format!(
                "远端 artifact {artifact_name} 已加密，但未配置加密密钥。请在同步设置中填写云数据加密密钥。"
            ),
            format!(
                "Remote artifact {artifact_name} is encrypted but no encryption key is configured. Set the cloud data encryption key in sync settings."
            ),
        ));
    }
    sync_crypto::decrypt(&bytes, key)
        .map_err(|e| AppError::Config(format!("Decryption of {artifact_name} failed: {e}")))
}

/// Result of inspecting a remote manifest's encryption metadata against this device's key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteEncryptionStatus {
    Unencrypted,
    Matched,
    MissingKey,
    KeyMismatch,
    UnsupportedVersion(u32),
    Malformed,
}

impl RemoteEncryptionStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unencrypted => "none",
            Self::Matched => "matched",
            Self::MissingKey => "missing_key",
            Self::KeyMismatch => "key_mismatch",
            Self::UnsupportedVersion(_) => "unsupported_version",
            Self::Malformed => "malformed",
        }
    }
}

/// Inspect whether the remote manifest is encrypted and whether `local_key` matches it.
pub(crate) fn inspect_remote_encryption(
    remote_manifest: Option<&SyncManifest>,
    local_key: &str,
) -> RemoteEncryptionStatus {
    let Some(enc) = remote_manifest.and_then(|m| m.encryption.as_ref()) else {
        return RemoteEncryptionStatus::Unencrypted;
    };

    if enc.version != sync_crypto::FORMAT_VERSION {
        return RemoteEncryptionStatus::UnsupportedVersion(enc.version);
    }

    let key = local_key.trim();
    if key.is_empty() {
        return RemoteEncryptionStatus::MissingKey;
    }

    match sync_crypto::verify_key_check(key, enc.version, &enc.salt, &enc.key_check) {
        sync_crypto::KeyCheckResult::Matched => RemoteEncryptionStatus::Matched,
        sync_crypto::KeyCheckResult::Mismatched => RemoteEncryptionStatus::KeyMismatch,
        sync_crypto::KeyCheckResult::UnsupportedVersion => {
            RemoteEncryptionStatus::UnsupportedVersion(enc.version)
        }
        sync_crypto::KeyCheckResult::MalformedMetadata => RemoteEncryptionStatus::Malformed,
    }
}

/// Guard uploads so a device without the encryption key (or with a mismatched key)
/// cannot silently overwrite an encrypted remote snapshot.
///
/// - Mismatched keys and unsupported/malformed encryption metadata are always refused.
/// - Downgrading an encrypted remote back to plaintext (`MissingKey`) is only allowed
///   when `allow_plaintext_overwrite` is explicitly `true` (never in auto-sync).
pub(crate) fn validate_upload_against_remote_encryption(
    remote_manifest: Option<&SyncManifest>,
    local_key: &str,
    allow_plaintext_overwrite: bool,
) -> Result<(), AppError> {
    match inspect_remote_encryption(remote_manifest, local_key) {
        RemoteEncryptionStatus::Unencrypted | RemoteEncryptionStatus::Matched => Ok(()),
        RemoteEncryptionStatus::MissingKey => {
            if allow_plaintext_overwrite {
                Ok(())
            } else {
                Err(localized(
                    "sync.encryption.remote_encrypted_missing_key",
                    "远端同步数据已加密，但当前设备未配置加密密钥，已阻止明文覆盖。请填写与其他设备一致的云数据加密密钥后再上传。",
                    "Remote sync data is encrypted, but this device has no encryption key configured. Enter the same Cloud Data Encryption Key used on your other devices before uploading.",
                ))
            }
        }
        RemoteEncryptionStatus::KeyMismatch => Err(localized(
            "sync.encryption.key_mismatch",
            "当前设备的云数据加密密钥与远端不匹配，已阻止上传。请填写与其他设备一致的云数据加密密钥。",
            "This device's Cloud Data Encryption Key does not match the encrypted remote snapshot. Enter the same key used on your other devices before uploading.",
        )),
        RemoteEncryptionStatus::UnsupportedVersion(version) => Err(localized(
            "sync.encryption.unsupported_version",
            format!("远端同步数据使用了不受支持的加密格式 (v{version})，请升级 CC Switch 后重试。"),
            format!("Remote sync data uses an unsupported encryption format (v{version}). Upgrade CC Switch and try again."),
        )),
        RemoteEncryptionStatus::Malformed => Err(localized(
            "sync.encryption.invalid_metadata",
            "远端 manifest 中的加密校验信息无效，已阻止上传。",
            "Remote manifest contains invalid encryption metadata; upload refused.",
        )),
    }
}

/// Fail-fast check on download before fetching potentially large artifacts.
fn validate_download_against_remote_encryption(
    remote_manifest: &SyncManifest,
    local_key: &str,
) -> Result<(), AppError> {
    match inspect_remote_encryption(Some(remote_manifest), local_key) {
        RemoteEncryptionStatus::Unencrypted | RemoteEncryptionStatus::Matched => Ok(()),
        RemoteEncryptionStatus::MissingKey => Err(localized(
            "sync.encryption.missing_key",
            "远端同步数据已加密，但当前设备未配置加密密钥。请在同步设置中填写云数据加密密钥。",
            "Remote sync data is encrypted, but no encryption key is configured. Set the Cloud Data Encryption Key in sync settings.",
        )),
        RemoteEncryptionStatus::KeyMismatch => Err(localized(
            "sync.encryption.download_key_mismatch",
            "当前设备的云数据加密密钥与远端不匹配，无法解密。请检查密钥是否与其他设备一致。",
            "This device's Cloud Data Encryption Key does not match the remote snapshot. Check that it matches your other devices.",
        )),
        RemoteEncryptionStatus::UnsupportedVersion(version) => Err(localized(
            "sync.encryption.unsupported_version",
            format!("远端同步数据使用了不受支持的加密格式 (v{version})，请升级 CC Switch 后重试。"),
            format!("Remote sync data uses an unsupported encryption format (v{version}). Upgrade CC Switch and try again."),
        )),
        RemoteEncryptionStatus::Malformed => Err(localized(
            "sync.encryption.invalid_metadata",
            "远端 manifest 中的加密校验信息无效，无法解密。",
            "Remote manifest contains invalid encryption metadata.",
        )),
    }
}

// ─── Types ───────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncEncryptionMeta {
    pub version: u32,
    pub salt: String,
    pub key_check: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SyncManifest {
    pub format: String,
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub db_compat_version: Option<u32>,
    pub device_name: String,
    pub created_at: String,
    pub artifacts: BTreeMap<String, ArtifactMeta>,
    pub snapshot_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encryption: Option<SyncEncryptionMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArtifactMeta {
    pub sha256: String,
    pub size: u64,
}

impl ArtifactMeta {
    /// All supported layouts verify the exact plaintext size after opening the body.
    /// Even without manifest encryption metadata, allow the full framing overhead.
    fn download_limit(&self, name: &str) -> Result<usize, AppError> {
        validate_snapshot_size(name, self.size, MAX_SYNC_ARTIFACT_BYTES)?;
        Ok(self.size as usize + sync_crypto::ENCRYPTION_OVERHEAD)
    }
}

pub(crate) struct LocalSnapshot {
    pub db_sql: Vec<u8>,
    pub skills_zip: Vec<u8>,
    pub manifest_bytes: Vec<u8>,
    pub manifest_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RemoteLayout {
    Current,
    Legacy,
}

impl RemoteLayout {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Legacy => "legacy",
        }
    }
}

// ─── Snapshot building ───────────────────────────────────────

pub(crate) fn build_local_snapshot(
    db: &crate::database::Database,
    encryption_key: &str,
) -> Result<LocalSnapshot, AppError> {
    // Keep the DB's skill rows and the filesystem SSOT at one logical point in
    // time. Skill writers take the matching write guard around both mutations.
    let _skill_state_guard = skill_state_read_guard();

    // Both transports finish this preflight before sending either artifact.
    let db_sql = db.export_sql_string_for_sync()?.into_bytes();
    validate_snapshot_size(REMOTE_DB_SQL, db_sql.len() as u64, MAX_SYNC_ARTIFACT_BYTES)?;
    let source = SkillService::ssot_path(crate::settings::get_skill_storage_location());
    let skills_zip = archive::zip_skills_ssot(db, &source)?;

    // Build artifact map and compute hashes
    let mut artifacts = BTreeMap::new();
    artifacts.insert(
        REMOTE_DB_SQL.to_string(),
        ArtifactMeta {
            sha256: sha256_hex(&db_sql),
            size: db_sql.len() as u64,
        },
    );
    artifacts.insert(
        REMOTE_SKILLS_ZIP.to_string(),
        ArtifactMeta {
            sha256: sha256_hex(&skills_zip),
            size: skills_zip.len() as u64,
        },
    );

    let encryption_key = encryption_key.trim();
    let encryption = if encryption_key.is_empty() {
        None
    } else {
        let (salt, key_check) = sync_crypto::compute_key_check(encryption_key).map_err(|e| {
            AppError::Config(format!("Failed to compute encryption key check: {e}"))
        })?;
        Some(SyncEncryptionMeta {
            version: sync_crypto::FORMAT_VERSION,
            salt,
            key_check,
        })
    };

    let snapshot_id = compute_snapshot_id(&artifacts);
    let manifest = SyncManifest {
        format: PROTOCOL_FORMAT.to_string(),
        version: PROTOCOL_VERSION,
        db_compat_version: Some(DB_COMPAT_VERSION),
        device_name: detect_system_device_name().unwrap_or_else(|| "Unknown Device".to_string()),
        created_at: Utc::now().to_rfc3339(),
        artifacts,
        snapshot_id,
        encryption,
    };
    let manifest_bytes = encode_manifest(&manifest, MAX_MANIFEST_BYTES)?;
    let manifest_hash = sha256_hex(&manifest_bytes);

    Ok(LocalSnapshot {
        db_sql,
        skills_zip,
        manifest_bytes,
        manifest_hash,
    })
}

// ─── Manifest handling ───────────────────────────────────────

fn encode_manifest(manifest: &SyncManifest, limit: usize) -> Result<Vec<u8>, AppError> {
    let bytes =
        serde_json::to_vec_pretty(manifest).map_err(|e| AppError::JsonSerialize { source: e })?;
    validate_snapshot_size(REMOTE_MANIFEST, bytes.len() as u64, limit as u64)?;
    Ok(bytes)
}

/// Compute a deterministic snapshot identity from artifact hashes.
///
/// BTreeMap iteration order is sorted by key, ensuring stability.
pub(crate) fn compute_snapshot_id(artifacts: &BTreeMap<String, ArtifactMeta>) -> String {
    let parts: Vec<String> = artifacts
        .iter()
        .map(|(name, meta)| format!("{}:{}", name, meta.sha256))
        .collect();
    sha256_hex(parts.join("|").as_bytes())
}

pub(crate) fn effective_db_compat_version(
    manifest: &SyncManifest,
    layout: RemoteLayout,
) -> Option<u32> {
    manifest
        .db_compat_version
        .or_else(|| (layout == RemoteLayout::Legacy).then_some(LEGACY_DB_COMPAT_VERSION))
}

fn validate_manifest_version(
    manifest: &SyncManifest,
    layout: RemoteLayout,
) -> Result<(), AppError> {
    if manifest.format != PROTOCOL_FORMAT {
        return Err(localized(
            "sync.manifest_format_incompatible",
            format!("远端 manifest 格式不兼容: {}", manifest.format),
            format!(
                "Remote manifest format is incompatible: {}",
                manifest.format
            ),
        ));
    }
    if manifest.version != PROTOCOL_VERSION {
        return Err(localized(
            "sync.manifest_version_incompatible",
            format!(
                "远端 manifest 协议版本不兼容: v{} (本地 v{PROTOCOL_VERSION})",
                manifest.version
            ),
            format!(
                "Remote manifest protocol version is incompatible: v{} (local v{PROTOCOL_VERSION})",
                manifest.version
            ),
        ));
    }
    let Some(db_compat_version) = effective_db_compat_version(manifest, layout) else {
        return Err(localized(
            "sync.manifest_db_version_missing",
            "远端 manifest 缺少数据库兼容版本",
            "Remote manifest is missing the database compatibility version.",
        ));
    };
    match layout {
        RemoteLayout::Current if db_compat_version != DB_COMPAT_VERSION => {
            return Err(localized(
                "sync.manifest_db_version_incompatible",
                format!(
                    "远端数据库快照版本不兼容: db-v{db_compat_version} (本地 db-v{DB_COMPAT_VERSION})"
                ),
                format!(
                    "Remote database snapshot version is incompatible: db-v{db_compat_version} (local db-v{DB_COMPAT_VERSION})"
                ),
            ));
        }
        RemoteLayout::Legacy if db_compat_version > DB_COMPAT_VERSION => {
            return Err(localized(
                "sync.manifest_db_version_incompatible",
                format!(
                    "远端数据库快照版本不兼容: db-v{db_compat_version} (本地最高支持 db-v{DB_COMPAT_VERSION})"
                ),
                format!(
                    "Remote database snapshot version is incompatible: db-v{db_compat_version} (local supports up to db-v{DB_COMPAT_VERSION})"
                ),
            ));
        }
        _ => {}
    }
    Ok(())
}

impl SyncManifest {
    /// The UI reads compatibility as a version check before inspecting encryption.
    /// Download preflight reports missing or oversized files with their own errors.
    pub(super) fn remote_info(
        &self,
        layout: RemoteLayout,
        remote_path: String,
        local_key: &str,
    ) -> serde_json::Value {
        let compatible = validate_manifest_version(self, layout).is_ok();
        let encryption_status = inspect_remote_encryption(Some(self), local_key);
        serde_json::json!({
            "deviceName": self.device_name,
            "createdAt": self.created_at,
            "snapshotId": self.snapshot_id,
            "version": self.version,
            "protocolVersion": self.version,
            "dbCompatVersion": effective_db_compat_version(self, layout),
            "compatible": compatible,
            "artifacts": self.artifacts.keys().collect::<Vec<_>>(),
            "layout": layout.as_str(),
            "remotePath": remote_path,
            "encrypted": self.encryption.is_some(),
            "encryptionStatus": encryption_status.as_str(),
        })
    }
}

// ─── Artifact verification ───────────────────────────────────

/// Transports supply their existing error keys and the authenticated GET operation.
pub(super) struct SnapshotDownload {
    pub missing_entry: &'static str,
    pub missing_file: &'static str,
}

struct RequiredArtifact<'a> {
    name: &'static str,
    meta: &'a ArtifactMeta,
    max_bytes: usize,
}

impl SnapshotDownload {
    /// Both layouts require a SQL file and a ZIP, including for an empty Skills store.
    /// Extra entries remain available for display but are never fetched.
    fn required_artifacts<'a>(
        &self,
        manifest: &'a SyncManifest,
    ) -> Result<[RequiredArtifact<'a>; 2], AppError> {
        let required = |name: &'static str| -> Result<_, AppError> {
            let meta = manifest.artifacts.get(name).ok_or_else(|| {
                localized(
                    self.missing_entry,
                    format!("manifest 中缺少 artifact: {name}"),
                    format!("Manifest missing artifact: {name}"),
                )
            })?;
            Ok(RequiredArtifact {
                name,
                meta,
                max_bytes: meta.download_limit(name)?,
            })
        };
        Ok([required(REMOTE_DB_SQL)?, required(REMOTE_SKILLS_ZIP)?])
    }

    pub(super) async fn fetch<F>(
        &self,
        manifest: &SyncManifest,
        layout: RemoteLayout,
        key: &str,
        mut get: impl FnMut(&'static str, usize) -> F,
    ) -> Result<[Vec<u8>; 2], AppError>
    where
        F: Future<Output = Result<Option<(Vec<u8>, Option<String>)>, AppError>> + Send,
    {
        // Preserve error precedence and validate both budgets before the first request.
        validate_manifest_version(manifest, layout)?;
        validate_download_against_remote_encryption(manifest, key)?;
        let required = self.required_artifacts(manifest)?;
        let mut files = [Vec::new(), Vec::new()];
        for (file, artifact) in files.iter_mut().zip(required) {
            let name = artifact.name;
            let (bytes, _) = get(name, artifact.max_bytes).await?.ok_or_else(|| {
                localized(
                    self.missing_file,
                    format!("远端缺少 artifact 文件: {name}"),
                    format!("Remote artifact file missing: {name}"),
                )
            })?;
            let bytes = decrypt_artifact_from_download(bytes, key, name)?;
            verify_artifact(&bytes, name, artifact.meta)?;
            *file = bytes;
        }
        Ok(files)
    }
}

fn size_label(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes % MIB == 0 {
        format!("{} MB", bytes / MIB)
    } else {
        format!("{bytes} B")
    }
}

fn validate_snapshot_size(artifact_name: &str, size: u64, max_bytes: u64) -> Result<(), AppError> {
    if size > max_bytes {
        let limit = size_label(max_bytes);
        return Err(localized(
            "sync.artifact_too_large",
            format!("{artifact_name} 超过同步文件大小上限（{limit}）"),
            format!("{artifact_name} exceeds the sync file size limit ({limit})"),
        ));
    }
    Ok(())
}

/// Verify that downloaded artifact bytes match the expected size and SHA-256 hash.
fn verify_artifact(bytes: &[u8], artifact_name: &str, meta: &ArtifactMeta) -> Result<(), AppError> {
    // Quick size check before expensive hash
    if bytes.len() as u64 != meta.size {
        return Err(localized(
            "sync.artifact_size_mismatch",
            format!(
                "artifact {artifact_name} 大小不匹配 (expected: {}, got: {})",
                meta.size,
                bytes.len(),
            ),
            format!(
                "Artifact {artifact_name} size mismatch (expected: {}, got: {})",
                meta.size,
                bytes.len(),
            ),
        ));
    }

    let actual_hash = sha256_hex(bytes);
    if actual_hash != meta.sha256 {
        return Err(localized(
            "sync.artifact_hash_mismatch",
            format!(
                "artifact {artifact_name} SHA256 校验失败 (expected: {}..., got: {}...)",
                meta.sha256.get(..8).unwrap_or(&meta.sha256),
                actual_hash.get(..8).unwrap_or(&actual_hash),
            ),
            format!(
                "Artifact {artifact_name} SHA256 verification failed (expected: {}..., got: {}...)",
                meta.sha256.get(..8).unwrap_or(&meta.sha256),
                actual_hash.get(..8).unwrap_or(&actual_hash),
            ),
        ));
    }
    Ok(())
}

// ─── Snapshot application ────────────────────────────────────

/// Both transport adapters finish verification before dispatching to a worker.
/// Owning the bytes lets a started restore finish even when its caller leaves.
pub(crate) struct DownloadedSnapshot {
    pub(super) db_sql: Vec<u8>,
    pub(super) skills_zip: Vec<u8>,
    pub(super) manifest_hash: String,
    pub(super) etag: Option<String>,
    pub(super) payload: serde_json::Value,
}

impl DownloadedSnapshot {
    pub(crate) fn apply(
        self,
        db: &crate::database::Database,
        store: impl FnOnce(WebDavSyncStatus) -> Result<(), AppError>,
    ) -> Result<serde_json::Value, AppError> {
        apply_snapshot(db, &self.db_sql, &self.skills_zip)?;
        persist_sync_success_best_effort(self.manifest_hash, self.etag, store);
        Ok(self.payload)
    }
}

fn apply_snapshot(
    db: &crate::database::Database,
    db_sql: &[u8],
    skills_zip: &[u8],
) -> Result<(), AppError> {
    let sql_str = std::str::from_utf8(db_sql).map_err(|e| {
        localized(
            "sync.sql_not_utf8",
            format!("SQL 非 UTF-8: {e}"),
            format!("SQL is not valid UTF-8: {e}"),
        )
    })?;
    // Exclude installs, uninstalls, updates, and local projection while Skills
    // are backed up/replaced and the corresponding database snapshot is applied.
    let _skill_state_guard = skill_state_write_guard();
    let skills_backup = archive::backup_current_skills()?;

    // Replace skills first, then import database; roll back skills on DB failure.
    archive::restore_skills_zip(skills_zip)?;

    if let Err(db_err) = db.import_sql_string_for_sync(sql_str) {
        return Err(skills_backup.rollback_after_import_error(db_err));
    }

    Ok(())
}

// ─── Utilities ───────────────────────────────────────────────

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

pub(crate) fn detect_system_device_name() -> Option<String> {
    let env_name = ["CC_SWITCH_DEVICE_NAME", "COMPUTERNAME", "HOSTNAME"]
        .iter()
        .filter_map(|key| std::env::var(key).ok())
        .find_map(|value| normalize_device_name(&value));

    if env_name.is_some() {
        return env_name;
    }

    let mut command = Command::new("hostname");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let hostname = String::from_utf8(output.stdout).ok()?;
    normalize_device_name(&hostname)
}

pub(crate) fn normalize_device_name(raw: &str) -> Option<String> {
    let compact = raw
        .chars()
        .fold(String::with_capacity(raw.len()), |mut acc, ch| {
            if ch.is_whitespace() {
                acc.push(' ');
            } else if !ch.is_control() {
                acc.push(ch);
            }
            acc
        });
    let normalized = compact.split_whitespace().collect::<Vec<_>>().join(" ");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    let limited = trimmed
        .chars()
        .take(MAX_DEVICE_NAME_LEN)
        .collect::<String>();
    if limited.is_empty() {
        None
    } else {
        Some(limited)
    }
}

// ─── Sync status persistence ─────────────────────────────────

/// Mark a completed transfer even if the local status file cannot be updated.
/// The snapshot itself is authoritative once upload or application succeeds.
pub(super) fn persist_sync_success_best_effort(
    manifest_hash: String,
    etag: Option<String>,
    store: impl FnOnce(WebDavSyncStatus) -> Result<(), AppError>,
) -> WebDavSyncStatus {
    let status = WebDavSyncStatus {
        last_sync_at: Some(Utc::now().timestamp()),
        last_error: None,
        last_error_source: None,
        last_local_manifest_hash: Some(manifest_hash.clone()),
        last_remote_manifest_hash: Some(manifest_hash),
        last_remote_etag: etag,
    };
    if let Err(err) = store(status.clone()) {
        log::warn!("[Sync] Persist sync status failed, keep operation success: {err}");
    }
    status
}

// ─── Tests ───────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[serial_test::serial]
    async fn sync_operation_waits_for_the_shared_snapshot_lock() {
        let guard = sync_mutex().lock().await;
        let operation = run_with_sync_lock(async { Ok(42) });
        tokio::pin!(operation);
        assert!(futures::poll!(operation.as_mut()).is_pending());
        drop(guard);
        assert_eq!(operation.await.unwrap(), 42);
    }

    fn artifact(sha256: &str, size: u64) -> ArtifactMeta {
        ArtifactMeta {
            sha256: sha256.to_string(),
            size,
        }
    }

    #[test]
    fn auto_sync_table_filter_covers_shared_configuration() {
        for table in [
            "providers",
            "provider_endpoints",
            "mcp_servers",
            "prompts",
            "skills",
            "skill_repos",
            "profiles",
            "settings",
            "proxy_config",
        ] {
            assert!(
                should_trigger_auto_sync_for_table(table),
                "{table} should trigger an automatic snapshot upload"
            );
        }

        assert!(should_trigger_auto_sync_for_table("  PROFILES  "));
        for table in [
            "proxy_request_logs",
            "provider_health",
            "session_log_sync",
            "model_pricing",
        ] {
            assert!(
                !should_trigger_auto_sync_for_table(table),
                "{table} should not trigger automatic snapshot upload"
            );
        }
    }

    #[test]
    fn snapshot_id_is_stable() {
        let mut artifacts = BTreeMap::new();
        artifacts.insert("db.sql".to_string(), artifact("abc123", 100));
        artifacts.insert("skills.zip".to_string(), artifact("def456", 200));

        let id1 = compute_snapshot_id(&artifacts);
        let id2 = compute_snapshot_id(&artifacts);
        assert_eq!(id1, id2);
    }

    #[test]
    fn snapshot_id_changes_with_artifacts() {
        let mut a1 = BTreeMap::new();
        a1.insert("db.sql".to_string(), artifact("hash-a", 1));

        let mut a2 = BTreeMap::new();
        a2.insert("db.sql".to_string(), artifact("hash-b", 1));

        assert_ne!(compute_snapshot_id(&a1), compute_snapshot_id(&a2));
    }

    #[test]
    fn sha256_hex_is_correct() {
        let hash = sha256_hex(b"hello");
        assert_eq!(
            hash,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
    }

    #[test]
    fn completed_transfer_replaces_stale_errors_and_records_both_hashes() {
        let status =
            persist_sync_success_best_effort("hash".into(), Some("etag".into()), |saved| {
                assert!(saved.last_sync_at.is_some());
                assert_eq!(saved.last_local_manifest_hash.as_deref(), Some("hash"));
                assert_eq!(saved.last_remote_manifest_hash.as_deref(), Some("hash"));
                assert_eq!(saved.last_remote_etag.as_deref(), Some("etag"));
                assert_eq!(saved.last_error, None);
                assert_eq!(saved.last_error_source, None);
                Ok(())
            });
        assert_eq!(status.last_remote_etag.as_deref(), Some("etag"));
        assert_eq!(status.last_error, None);
    }

    #[test]
    fn failed_status_write_keeps_the_completed_transfer_in_memory() {
        let status = persist_sync_success_best_effort("hash".into(), None, |_| {
            Err(AppError::Config("boom".to_string()))
        });
        assert_eq!(status.last_remote_etag, None);
        assert_eq!(status.last_local_manifest_hash.as_deref(), Some("hash"));
    }

    #[test]
    fn rejected_download_never_records_success() {
        let snapshot = DownloadedSnapshot {
            db_sql: vec![0xff],
            skills_zip: vec![],
            manifest_hash: "hash".into(),
            etag: None,
            payload: serde_json::json!({"status": "downloaded"}),
        };
        let db = crate::database::Database::memory().unwrap();
        assert!(snapshot
            .apply(&db, |_| panic!("invalid SQL marked as applied"))
            .is_err());
    }

    fn manifest_with(format: &str, version: u32, db_compat_version: Option<u32>) -> SyncManifest {
        let mut artifacts = BTreeMap::new();
        artifacts.insert("db.sql".to_string(), artifact("abc", 1));
        artifacts.insert("skills.zip".to_string(), artifact("def", 2));
        SyncManifest {
            format: format.to_string(),
            version,
            db_compat_version,
            device_name: "My MacBook".to_string(),
            created_at: "2026-02-12T00:00:00Z".to_string(),
            artifacts,
            snapshot_id: "snap-1".to_string(),
            encryption: None,
        }
    }

    const DOWNLOAD: SnapshotDownload = SnapshotDownload {
        missing_entry: "test.manifest_missing_artifact",
        missing_file: "test.remote_missing_artifact",
    };

    #[test]
    fn remote_info_checks_layout_versions_even_with_an_empty_artifact_map() {
        let mut manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        manifest.artifacts.clear();

        let legacy = manifest.remote_info(RemoteLayout::Legacy, "v2/profile".into(), "");
        assert_eq!(legacy["compatible"], true);
        assert_eq!(legacy["dbCompatVersion"], LEGACY_DB_COMPAT_VERSION);
        assert_eq!(legacy["remotePath"], "v2/profile");
        assert_eq!(legacy["artifacts"], serde_json::json!([]));

        let current = manifest.remote_info(RemoteLayout::Current, "current".into(), "");
        assert_eq!(current["compatible"], false);
        assert_eq!(
            current.get("dbCompatVersion"),
            Some(&serde_json::Value::Null)
        );
    }

    #[tokio::test]
    async fn incomplete_or_oversized_manifests_never_start_an_artifact_get() {
        for (layout, version) in [
            (RemoteLayout::Current, Some(DB_COMPAT_VERSION)),
            (RemoteLayout::Legacy, None),
            (RemoteLayout::Legacy, Some(LEGACY_DB_COMPAT_VERSION)),
        ] {
            let valid = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, version);
            for (missing, oversized) in [
                (None, None),
                (Some(REMOTE_DB_SQL), None),
                (Some(REMOTE_SKILLS_ZIP), None),
                (None, Some(REMOTE_DB_SQL)),
                (None, Some(REMOTE_SKILLS_ZIP)),
            ] {
                let mut manifest = valid.clone();
                if let Some(name) = missing {
                    manifest.artifacts.remove(name);
                } else if let Some(name) = oversized {
                    manifest.artifacts.get_mut(name).unwrap().size = MAX_SYNC_ARTIFACT_BYTES + 1;
                } else {
                    manifest.artifacts.clear();
                }
                let info = manifest.remote_info(layout, "profile".into(), "");
                assert_eq!(info["compatible"], true);
                let mut requests = 0;
                let result = DOWNLOAD
                    .fetch(&manifest, layout, "", |_, _| {
                        requests += 1;
                        std::future::ready(Ok(None))
                    })
                    .await;
                assert_eq!(requests, 0);
                let AppError::Localized { key, en, .. } = result.unwrap_err() else {
                    panic!("expected a localized preflight error");
                };
                assert_eq!(
                    key,
                    if oversized.is_some() {
                        "sync.artifact_too_large"
                    } else {
                        DOWNLOAD.missing_entry
                    }
                );
                assert!(en.contains(missing.or(oversized).unwrap_or(REMOTE_DB_SQL)));
            }
        }
    }

    #[tokio::test]
    async fn legacy_download_verifies_required_files_in_order_and_ignores_extra_entries() {
        let mut manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        for (name, data) in [
            (REMOTE_DB_SQL, b"db".as_slice()),
            (REMOTE_SKILLS_ZIP, b"zip".as_slice()),
        ] {
            manifest.artifacts.insert(
                name.to_owned(),
                artifact(&sha256_hex(data), data.len() as u64),
            );
        }
        manifest
            .artifacts
            .insert("extra".into(), artifact("unused", u64::MAX));
        assert!(validate_manifest_version(&manifest, RemoteLayout::Legacy).is_ok());
        let mut requests = Vec::new();
        let [sql, zip] = DOWNLOAD
            .fetch(&manifest, RemoteLayout::Legacy, "", |name, limit| {
                requests.push((name, limit));
                let bytes = if name == REMOTE_DB_SQL {
                    b"db".to_vec()
                } else {
                    b"zip".to_vec()
                };
                std::future::ready(Ok(Some((bytes, None))))
            })
            .await
            .unwrap();
        let overhead = sync_crypto::ENCRYPTION_OVERHEAD;
        assert_eq!(
            requests,
            [
                (REMOTE_DB_SQL, 2 + overhead),
                (REMOTE_SKILLS_ZIP, 3 + overhead)
            ]
        );
        assert_eq!(sql, b"db");
        assert_eq!(zip, b"zip");
    }

    #[tokio::test]
    async fn download_stops_on_missing_or_invalid_first_file() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        for (response, expected) in [
            (None, DOWNLOAD.missing_file),
            (Some((vec![0u8], None)), "sync.artifact_hash_mismatch"),
        ] {
            let mut requests = Vec::new();
            let result = DOWNLOAD
                .fetch(&manifest, RemoteLayout::Current, "", |name, _| {
                    requests.push(name);
                    std::future::ready(Ok(response.clone()))
                })
                .await;
            assert_eq!(requests, [REMOTE_DB_SQL]);
            assert!(matches!(result, Err(AppError::Localized { key, .. }) if key == expected));
        }
    }

    #[test]
    fn validate_manifest_compat_accepts_supported_manifest() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        assert!(validate_manifest_version(&manifest, RemoteLayout::Current).is_ok());
    }

    #[test]
    fn validate_manifest_compat_rejects_wrong_format() {
        let manifest = manifest_with("other-format", PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        assert!(validate_manifest_version(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_rejects_wrong_version() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION + 1,
            Some(DB_COMPAT_VERSION),
        );
        assert!(validate_manifest_version(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_accepts_legacy_manifest_without_db_compat() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        assert!(validate_manifest_version(&manifest, RemoteLayout::Legacy).is_ok());
    }

    #[test]
    fn validate_manifest_compat_rejects_current_manifest_with_wrong_db_compat() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION,
            Some(LEGACY_DB_COMPAT_VERSION),
        );
        assert!(validate_manifest_version(&manifest, RemoteLayout::Current).is_err());
    }

    #[test]
    fn validate_manifest_compat_rejects_legacy_manifest_from_newer_db_generation() {
        let manifest = manifest_with(
            PROTOCOL_FORMAT,
            PROTOCOL_VERSION,
            Some(DB_COMPAT_VERSION + 1),
        );
        assert!(validate_manifest_version(&manifest, RemoteLayout::Legacy).is_err());
    }

    #[test]
    fn effective_db_compat_version_defaults_legacy_layout_to_v5() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        assert_eq!(
            effective_db_compat_version(&manifest, RemoteLayout::Legacy),
            Some(LEGACY_DB_COMPAT_VERSION)
        );
        assert_eq!(
            effective_db_compat_version(&manifest, RemoteLayout::Current),
            None
        );
    }

    #[test]
    fn normalize_device_name_returns_none_for_blank_input() {
        assert_eq!(normalize_device_name("   \n\t  "), None);
    }

    #[test]
    fn normalize_device_name_collapses_whitespace_and_drops_control_chars() {
        assert_eq!(
            normalize_device_name("  Mac\tBook \n Pro\u{0007} "),
            Some("Mac Book Pro".to_string())
        );
    }

    #[test]
    fn normalize_device_name_truncates_to_max_len() {
        let long = "a".repeat(80);
        assert_eq!(normalize_device_name(&long).map(|s| s.len()), Some(64));
    }

    #[test]
    fn manifest_serialization_uses_device_name_only() {
        let manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        let value = serde_json::to_value(&manifest).expect("serialize manifest");
        assert!(
            value.get("deviceName").is_some(),
            "manifest should contain deviceName"
        );
        assert_eq!(
            value.get("dbCompatVersion").and_then(|v| v.as_u64()),
            Some(DB_COMPAT_VERSION as u64)
        );
        assert!(
            value.get("deviceId").is_none(),
            "manifest should not contain deviceId"
        );
    }

    #[test]
    fn snapshot_size_errors_name_the_file_and_limit_in_both_languages() {
        for name in [REMOTE_DB_SQL, REMOTE_SKILLS_ZIP, REMOTE_MANIFEST] {
            let AppError::Localized { key, zh, en } =
                validate_snapshot_size(name, 9, 8).unwrap_err()
            else {
                panic!("expected a localized sync file size error");
            };
            assert_eq!(key, "sync.artifact_too_large");
            assert_eq!(zh, format!("{name} 超过同步文件大小上限（8 B）"));
            assert_eq!(en, format!("{name} exceeds the sync file size limit (8 B)"));
        }
    }

    #[test]
    fn upload_limits_cover_sql_and_the_exact_pretty_printed_manifest() {
        assert!(validate_snapshot_size(
            REMOTE_DB_SQL,
            MAX_SYNC_ARTIFACT_BYTES,
            MAX_SYNC_ARTIFACT_BYTES
        )
        .is_ok());
        assert!(validate_snapshot_size(
            REMOTE_DB_SQL,
            MAX_SYNC_ARTIFACT_BYTES + 1,
            MAX_SYNC_ARTIFACT_BYTES
        )
        .is_err());
        let mut manifest =
            manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        manifest.device_name = "设备".into();
        let expected = serde_json::to_vec_pretty(&manifest).unwrap();
        assert_eq!(
            encode_manifest(&manifest, expected.len()).unwrap(),
            expected
        );
        assert!(matches!(
            encode_manifest(&manifest, expected.len() - 1),
            Err(AppError::Localized {
                key: "sync.artifact_too_large",
                ..
            })
        ));
    }

    #[test]
    fn download_limit_rejects_oversized_artifacts_before_adding_framing() {
        for size in [MAX_SYNC_ARTIFACT_BYTES + 1, u64::MAX] {
            assert!(matches!(
                artifact("hash", size).download_limit(REMOTE_SKILLS_ZIP),
                Err(AppError::Localized {
                    key: "sync.artifact_too_large",
                    ..
                })
            ));
        }
    }

    #[test]
    fn download_limit_uses_plaintext_size_and_fixed_framing_for_all_layouts() {
        for (layout, version) in [
            (RemoteLayout::Current, Some(DB_COMPAT_VERSION)),
            (RemoteLayout::Legacy, None),
            (RemoteLayout::Legacy, Some(LEGACY_DB_COMPAT_VERSION)),
            (RemoteLayout::Legacy, Some(DB_COMPAT_VERSION)),
        ] {
            let mut manifest = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, version);
            assert!(validate_manifest_version(&manifest, layout).is_ok());
            for size in [0, 7, MAX_SYNC_ARTIFACT_BYTES] {
                manifest.artifacts.get_mut(REMOTE_DB_SQL).unwrap().size = size;
                let budget = manifest.artifacts[REMOTE_DB_SQL]
                    .download_limit(REMOTE_DB_SQL)
                    .unwrap();
                assert_eq!(budget, size as usize + sync_crypto::ENCRYPTION_OVERHEAD);
            }
        }
    }

    #[test]
    fn legacy_artifact_size_is_required_even_without_version_or_encryption_metadata() {
        let legacy = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        let mut json = serde_json::to_value(&legacy).unwrap();
        assert!(json.get("dbCompatVersion").is_none() && json.get("encryption").is_none());
        let parsed: SyncManifest = serde_json::from_value(json.clone()).unwrap();
        assert!(validate_manifest_version(&parsed, RemoteLayout::Legacy).is_ok());
        json["artifacts"][REMOTE_DB_SQL]
            .as_object_mut()
            .unwrap()
            .remove("size");
        assert!(serde_json::from_value::<SyncManifest>(json).is_err());
    }

    #[test]
    fn download_timeout_tracks_the_wire_budget_at_the_throughput_boundary() {
        let boundary = 16 * 1024 - sync_crypto::ENCRYPTION_OVERHEAD as u64;
        for (size, secs) in [
            (0, 300),
            (boundary - 1, 300),
            (boundary, 301),
            (boundary + 1, 301),
        ] {
            let budget = artifact("hash", size)
                .download_limit(REMOTE_DB_SQL)
                .unwrap();
            assert_eq!(transfer::transfer_timeout(budget as u64).as_secs(), secs);
        }
    }

    #[test]
    fn verify_artifact_rejects_size_mismatch() {
        let meta = artifact("abc123", 100);
        let bytes = vec![0u8; 50];
        let err = verify_artifact(&bytes, "test.bin", &meta)
            .expect_err("size mismatch should be rejected");
        assert!(
            err.to_string().contains("mismatch") || err.to_string().contains("不匹配"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_artifact_rejects_hash_mismatch() {
        let meta = ArtifactMeta {
            sha256: "0000000000000000000000000000000000000000000000000000000000000000".to_string(),
            size: 5,
        };
        let bytes = b"hello";
        let err = verify_artifact(bytes, "test.bin", &meta)
            .expect_err("hash mismatch should be rejected");
        assert!(
            err.to_string().contains("verification failed") || err.to_string().contains("校验失败"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn verify_artifact_accepts_matching_data() {
        let data = b"hello";
        let meta = ArtifactMeta {
            sha256: sha256_hex(data),
            size: data.len() as u64,
        };
        assert!(verify_artifact(data, "test.bin", &meta).is_ok());
    }

    #[test]
    fn encrypt_artifact_passthrough_when_key_blank() {
        let (bytes, mime) =
            encrypt_artifact_for_upload(b"plain sql".to_vec(), "application/sql", "   ").unwrap();
        assert_eq!(bytes, b"plain sql");
        assert_eq!(mime, "application/sql");
        let meta = artifact(&sha256_hex(&bytes), bytes.len() as u64);
        assert!(bytes.len() <= meta.download_limit(REMOTE_DB_SQL).unwrap());
        for key in ["", "configured-later"] {
            let opened = decrypt_artifact_from_download(bytes.clone(), key, "db.sql").unwrap();
            verify_artifact(&opened, REMOTE_DB_SQL, &meta).unwrap();
            assert_eq!(opened, b"plain sql");
        }
    }

    #[test]
    fn encrypt_and_decrypt_artifact_roundtrip() {
        let (bytes, mime) =
            encrypt_artifact_for_upload(b"secret sql".to_vec(), "application/sql", " my-key ")
                .unwrap();
        assert_eq!(mime, "application/octet-stream");
        assert!(sync_crypto::is_encrypted(&bytes));
        assert_ne!(bytes, b"secret sql");

        // Legacy manifests can lack encryption metadata. Detection uses the body.
        let mut legacy = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, None);
        legacy.artifacts.insert(
            REMOTE_DB_SQL.to_string(),
            artifact(&sha256_hex(b"secret sql"), b"secret sql".len() as u64),
        );
        assert!(validate_manifest_version(&legacy, RemoteLayout::Legacy).is_ok());
        validate_download_against_remote_encryption(&legacy, "my-key").unwrap();
        let meta = &legacy.artifacts[REMOTE_DB_SQL];
        assert_eq!(bytes.len(), meta.download_limit(REMOTE_DB_SQL).unwrap());
        let opened = decrypt_artifact_from_download(bytes, "my-key", "db.sql").unwrap();
        verify_artifact(&opened, REMOTE_DB_SQL, meta).unwrap();
        assert_eq!(opened, b"secret sql");
    }

    #[test]
    fn decrypt_artifact_requires_key_when_encrypted() {
        let (bytes, _) =
            encrypt_artifact_for_upload(b"secret sql".to_vec(), "application/sql", "my-key")
                .unwrap();
        let err = decrypt_artifact_from_download(bytes, "", "db.sql").unwrap_err();
        assert!(
            err.to_string().contains("encryption key") || err.to_string().contains("加密密钥"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn decrypt_artifact_rejects_wrong_key() {
        let (bytes, _) =
            encrypt_artifact_for_upload(b"secret sql".to_vec(), "application/sql", "right-key")
                .unwrap();
        assert!(decrypt_artifact_from_download(bytes, "wrong-key", "db.sql").is_err());
    }

    fn encrypted_manifest(passphrase: &str) -> SyncManifest {
        let (salt, key_check) = sync_crypto::compute_key_check(passphrase).unwrap();
        let mut manifest =
            manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        manifest.encryption = Some(SyncEncryptionMeta {
            version: sync_crypto::FORMAT_VERSION,
            salt,
            key_check,
        });
        manifest
    }

    #[test]
    fn manifest_omits_encryption_field_when_unencrypted() {
        let plain = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        let val = serde_json::to_value(&plain).unwrap();
        assert!(val.get("encryption").is_none());

        let enc = encrypted_manifest("my-key");
        let enc_val = serde_json::to_value(&enc).unwrap();
        assert_eq!(
            enc_val
                .pointer("/encryption/version")
                .and_then(|v| v.as_u64()),
            Some(sync_crypto::FORMAT_VERSION as u64)
        );
        assert!(enc_val.pointer("/encryption/salt").is_some());
        assert!(enc_val.pointer("/encryption/keyCheck").is_some());
    }

    #[test]
    fn upload_guard_allows_unencrypted_or_empty_remote() {
        assert!(validate_upload_against_remote_encryption(None, "", false).is_ok());
        assert!(validate_upload_against_remote_encryption(None, "new-key", false).is_ok());

        let plain = manifest_with(PROTOCOL_FORMAT, PROTOCOL_VERSION, Some(DB_COMPAT_VERSION));
        assert!(validate_upload_against_remote_encryption(Some(&plain), "", false).is_ok());
        assert!(validate_upload_against_remote_encryption(Some(&plain), "new-key", false).is_ok());
    }

    #[test]
    fn upload_guard_blocks_plaintext_overwrite_unless_explicitly_confirmed() {
        let remote = encrypted_manifest("shared-key");

        // Auto-sync / unconfirmed upload without key is refused
        assert!(validate_upload_against_remote_encryption(Some(&remote), "", false).is_err());
        assert!(validate_upload_against_remote_encryption(Some(&remote), "   ", false).is_err());

        // Explicit manual confirmation allows going back to plaintext
        assert!(validate_upload_against_remote_encryption(Some(&remote), "", true).is_ok());
    }

    #[test]
    fn upload_guard_always_refuses_mismatched_key_even_when_flag_set() {
        let remote = encrypted_manifest("device-a-key");

        // Matching key passes
        assert!(
            validate_upload_against_remote_encryption(Some(&remote), "device-a-key", false).is_ok()
        );
        // Mismatched key is ALWAYS refused
        assert!(
            validate_upload_against_remote_encryption(Some(&remote), "device-b-key", false)
                .is_err()
        );
        assert!(
            validate_upload_against_remote_encryption(Some(&remote), "device-b-key", true).is_err()
        );
    }

    #[test]
    fn upload_guard_refuses_unsupported_encryption_version() {
        let mut remote = encrypted_manifest("shared-key");
        remote.encryption.as_mut().unwrap().version = sync_crypto::FORMAT_VERSION + 1;

        assert!(
            validate_upload_against_remote_encryption(Some(&remote), "shared-key", false).is_err()
        );
        assert!(validate_upload_against_remote_encryption(Some(&remote), "", true).is_err());
    }

    #[tokio::test]
    async fn download_guard_validates_key_before_fetching_artifacts() {
        let mut remote = encrypted_manifest("shared-key");
        assert!(validate_download_against_remote_encryption(&remote, "shared-key").is_ok());
        remote.artifacts.clear();
        let info = remote.remote_info(RemoteLayout::Current, "profile".into(), "");
        assert_eq!(info["compatible"], true);
        assert_eq!(info["encryptionStatus"], "missing_key");
        for (key, expected) in [
            ("", "sync.encryption.missing_key"),
            ("wrong-key", "sync.encryption.download_key_mismatch"),
        ] {
            let mut requested = false;
            let result = DOWNLOAD
                .fetch(&remote, RemoteLayout::Current, key, |_, _| {
                    requested = true;
                    std::future::ready(Ok(None))
                })
                .await;
            assert!(!requested);
            assert!(matches!(result, Err(AppError::Localized { key, .. }) if key == expected));
        }
    }
}
