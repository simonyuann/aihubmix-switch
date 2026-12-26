use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};

use tempfile::{tempdir, TempDir};
use zip::write::SimpleFileOptions;
use zip::DateTime;

use crate::error::AppError;
use crate::services::skill::SkillService;

use super::{
    io_context_localized, localized, size_label, validate_snapshot_size, MAX_SYNC_ARTIFACT_BYTES,
    REMOTE_SKILLS_ZIP,
};

#[derive(Clone, Copy)]
struct ArchiveLimits {
    max_entries: usize,
    max_bytes: u64,
}

/// The entry count, expanded bytes and finished ZIP must fit on both ends.
///
/// skills.zip 打包的是用户已安装的全部技能，单个大型技能（如 ppt-master，13k+ 文件）
/// 就能超过原来的 10_000；与 `services/skill.rs` 的 `MAX_ARCHIVE_ENTRIES` 保持一致，
/// 否则技能装得上、同步却恢复不了。字节上限 `MAX_SYNC_ARTIFACT_BYTES` 仍然兜底。
const SKILLS_LIMITS: ArchiveLimits = ArchiveLimits {
    max_entries: 30_000,
    max_bytes: MAX_SYNC_ARTIFACT_BYTES,
};

impl ArchiveLimits {
    fn check_entries(self, count: usize) -> Result<(), AppError> {
        if count > self.max_entries {
            return Err(localized(
                "webdav.sync.skills_zip_too_many_entries",
                format!(
                    "skills.zip 条目数过多（{count}），上限 {}",
                    self.max_entries
                ),
                format!(
                    "skills.zip has too many entries ({count}), limit is {}",
                    self.max_entries
                ),
            ));
        }
        Ok(())
    }
}

struct ZipState {
    limits: ArchiveLimits,
    visited: HashSet<PathBuf>,
    entries: usize,
    total_bytes: u64,
}

pub(super) struct SkillsBackup {
    temporary_dir: Option<TempDir>,
    backup_dir: PathBuf,
    ssot_path: PathBuf,
    existed: bool,
}

fn ssot_dir_error(error: impl std::fmt::Display) -> AppError {
    localized(
        "webdav.sync.skills_ssot_dir_failed",
        format!("获取 Skills SSOT 目录失败: {error}"),
        format!("Failed to resolve Skills SSOT directory: {error}"),
    )
}

/// The snapshot caller holds the skills read guard across the SQL export and this lookup.
pub(super) fn zip_skills_ssot(
    db: &crate::database::Database,
    source: &Path,
) -> Result<Vec<u8>, AppError> {
    // Only a genuinely absent root can be first use. A dangling link is an existing entry.
    let source = match fs::symlink_metadata(source) {
        Ok(_) => Some(source),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            if !db.get_all_installed_skills()?.is_empty() {
                return Err(localized(
                    "sync.skills_directory_missing",
                    "仍有已安装的 Skills，但本地技能目录缺失。请检查存储位置后重试上传。",
                    "Skills are installed but the local Skills directory is missing. Check the storage location before uploading again.",
                ));
            }
            None
        }
        Err(error) => return Err(ssot_dir_error(error)),
    };
    zip_skills_dir(source, SKILLS_LIMITS)
}

fn zip_skills_dir(source: Option<&Path>, limits: ArchiveLimits) -> Result<Vec<u8>, AppError> {
    // Keep a single private file handle through finalization and the bounded read.
    let file = tempfile::tempfile().map_err(|e| {
        io_context_localized(
            "sync.snapshot_tmpdir_failed",
            "创建快照临时文件失败",
            "Failed to create temporary snapshot file",
            e,
        )
    })?;
    let mut writer = zip::ZipWriter::new(file);
    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(DateTime::default());

    if let Some(source) = source {
        let root = fs::canonicalize(source).map_err(ssot_dir_error)?;
        let mut state = ZipState {
            limits,
            visited: HashSet::from([root.clone()]),
            entries: 0,
            total_bytes: 0,
        };
        zip_dir_recursive(&root, &root, &mut writer, options, &mut state)?;
    }

    let mut file = writer.finish().map_err(|e| {
        localized(
            "webdav.sync.skills_zip_write_failed",
            format!("写入 skills.zip 失败: {e}"),
            format!("Failed to write skills.zip: {e}"),
        )
    })?;
    let io_error = |e| AppError::io(REMOTE_SKILLS_ZIP, e);
    let size = file.metadata().map_err(io_error)?.len();
    validate_snapshot_size(REMOTE_SKILLS_ZIP, size, limits.max_bytes)?;
    file.rewind().map_err(io_error)?;
    let mut bytes = vec![0; size as usize];
    file.read_exact(&mut bytes).map_err(io_error)?;
    Ok(bytes)
}

pub(super) fn restore_skills_zip(raw: &[u8]) -> Result<(), AppError> {
    restore_skills_zip_with_ssot(raw, || SkillService::get_ssot_dir().map_err(ssot_dir_error))
}

fn restore_skills_zip_with_ssot(
    raw: &[u8],
    resolve_ssot: impl FnOnce() -> Result<PathBuf, AppError>,
) -> Result<(), AppError> {
    let tmp = tempdir().map_err(|e| {
        io_context_localized(
            "webdav.sync.skills_extract_tmpdir_failed",
            "创建 skills 解压临时目录失败",
            "Failed to create temporary directory for skills extraction",
            e,
        )
    })?;
    let zip_path = tmp.path().join(REMOTE_SKILLS_ZIP);
    fs::write(&zip_path, raw).map_err(|e| AppError::io(&zip_path, e))?;

    let file = fs::File::open(&zip_path).map_err(|e| AppError::io(&zip_path, e))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| {
        localized(
            "webdav.sync.skills_zip_parse_failed",
            format!("解析 skills.zip 失败: {e}"),
            format!("Failed to parse skills.zip: {e}"),
        )
    })?;

    let extracted = tmp.path().join("skills-extracted");
    fs::create_dir_all(&extracted).map_err(|e| AppError::io(&extracted, e))?;

    SKILLS_LIMITS.check_entries(archive.len())?;

    let mut total_bytes: u64 = 0;
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).map_err(|e| {
            localized(
                "webdav.sync.skills_zip_entry_read_failed",
                format!("读取 ZIP 项失败: {e}"),
                format!("Failed to read ZIP entry: {e}"),
            )
        })?;
        let Some(safe_name) = entry.enclosed_name() else {
            continue;
        };
        let out_path = extracted.join(safe_name);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| AppError::io(&out_path, e))?;
            continue;
        }
        #[cfg(unix)]
        let restored_mode = if entry.is_symlink() {
            0o644
        } else {
            entry
                .unix_mode()
                .map(sanitize_regular_file_unix_mode)
                .unwrap_or(0o644)
        };
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).map_err(|e| AppError::io(parent, e))?;
        }
        {
            #[cfg(unix)]
            let mut out = {
                use std::os::unix::fs::OpenOptionsExt;
                if out_path.is_file() {
                    fs::remove_file(&out_path).map_err(|e| AppError::io(&out_path, e))?;
                }
                fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(restored_mode)
                    .open(&out_path)
                    .map_err(|e| AppError::io(&out_path, e))?
            };
            #[cfg(not(unix))]
            let mut out = fs::File::create(&out_path).map_err(|e| AppError::io(&out_path, e))?;
            copy_entry_with_total_limit(
                &mut entry,
                &mut out,
                &mut total_bytes,
                SKILLS_LIMITS.max_bytes,
                &out_path,
                |e| AppError::io(&out_path, e),
            )?;
        }
    }

    let ssot = resolve_ssot()?;
    replace_skills_dir(Some(&extracted), &ssot, &RealSkillsFs)
}

// Keep filesystem failures injectable without touching process-global state in tests.
trait SkillsFs {
    fn copy_dir(&self, source: &Path, destination: &Path) -> Result<(), AppError> {
        copy_dir_recursive(source, destination)
    }

    fn rename(&self, source: &Path, destination: &Path) -> std::io::Result<()> {
        fs::rename(source, destination)
    }

    fn remove_dir_all(&self, path: &Path) -> std::io::Result<()> {
        fs::remove_dir_all(path)
    }
}

struct RealSkillsFs;
impl SkillsFs for RealSkillsFs {}

/// Stage on the SSOT filesystem before moving live skills. Only this attempt's
/// directory is ever cleaned up; an older recovery copy may be the only intact one.
fn replace_skills_dir(
    source: Option<&Path>,
    ssot: &Path,
    operations: &impl SkillsFs,
) -> Result<(), AppError> {
    if let Some(source) = source {
        // copy_dir_recursive intentionally skips missing sources in other callers.
        // A missing recovery snapshot must not be interpreted as an empty snapshot.
        if !fs::metadata(source)
            .map_err(|e| AppError::io(source, e))?
            .is_dir()
        {
            return Err(AppError::io(
                source,
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Skills source is not a directory",
                ),
            ));
        }
    }
    let parent = ssot.parent().ok_or_else(|| {
        AppError::io(
            ssot,
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Skills path has no parent",
            ),
        )
    })?;
    let transaction = tempfile::Builder::new()
        .prefix(".skills-restore-")
        .tempdir_in(parent)
        .map_err(|e| AppError::io(parent, e))?;
    let staged = transaction.path().join("new");
    let previous = transaction.path().join("previous");
    if let Some(source) = source {
        operations.copy_dir(source, &staged)?;
    }

    // Disable automatic cleanup BEFORE the first rename: once live skills move
    // here, even unwinding must not delete the only complete original tree.
    let transaction = transaction.keep();
    let had_live = ssot.exists();
    if had_live {
        if let Err(error) = operations.rename(ssot, &previous) {
            cleanup_skills_transaction(&transaction, operations);
            return Err(skills_rename_error(ssot, &previous, error));
        }
    }

    if source.is_some() {
        if let Err(error) = operations.rename(&staged, ssot) {
            let install_error = skills_rename_error(&staged, ssot, error);
            if had_live {
                // Do not delete a live path that appeared meanwhile. A conflict
                // must leave the original tree in its recovery directory.
                if let Err(error) = operations.rename(&previous, ssot) {
                    let rollback_error = skills_rename_error(&previous, ssot, error);
                    return Err(localized(
                        "webdav.sync.skills_replace_and_rollback_failed",
                        format!("替换 Skills 失败: {install_error}; 回滚也失败: {rollback_error}; 原 Skills 保留在 {}", previous.display()),
                        format!("Skills replacement failed: {install_error}; rollback also failed: {rollback_error}; original skills retained at {}", previous.display()),
                    ));
                }
            }
            cleanup_skills_transaction(&transaction, operations);
            return Err(install_error);
        }
    }

    // Files are committed. Cleanup failure must not report a failed restore and
    // cause apply_snapshot to skip the matching database import.
    cleanup_skills_transaction(&transaction, operations);
    Ok(())
}

fn skills_rename_error(source: &Path, destination: &Path, error: std::io::Error) -> AppError {
    io_context_localized(
        "webdav.sync.skills_rename_failed",
        format!(
            "移动 Skills 目录失败（{} → {}）",
            source.display(),
            destination.display()
        ),
        format!(
            "Failed to move skills directory ({} -> {})",
            source.display(),
            destination.display()
        ),
        error,
    )
}

fn cleanup_skills_transaction(path: &Path, operations: &impl SkillsFs) {
    if let Err(error) = operations.remove_dir_all(path) {
        // remove_dir_all may have removed only part of the directory.
        log::warn!(
            "[Sync] Skills restore cleanup failed at {}: {error}",
            path.display()
        );
    }
}

pub(super) fn backup_current_skills() -> Result<SkillsBackup, AppError> {
    let ssot = SkillService::get_ssot_dir().map_err(ssot_dir_error)?;
    let tmp = tempdir().map_err(|e| {
        io_context_localized(
            "webdav.sync.skills_backup_tmpdir_failed",
            "创建 skills 备份临时目录失败",
            "Failed to create temporary directory for skills backup",
            e,
        )
    })?;
    let backup_dir = tmp.path().join("skills-backup");

    let existed = ssot.exists();
    if existed {
        copy_dir_recursive(&ssot, &backup_dir)?;
    }

    Ok(SkillsBackup {
        temporary_dir: Some(tmp),
        backup_dir,
        ssot_path: ssot,
        existed,
    })
}

fn restore_skills_from_backup(backup: &SkillsBackup) -> Result<(), AppError> {
    replace_skills_dir(
        backup.existed.then_some(backup.backup_dir.as_path()),
        &backup.ssot_path,
        &RealSkillsFs,
    )
}

impl SkillsBackup {
    pub(super) fn rollback_after_import_error(self, db_error: AppError) -> AppError {
        self.rollback_after_import_error_with(db_error, restore_skills_from_backup)
    }

    fn rollback_after_import_error_with(
        mut self,
        db_error: AppError,
        rollback: impl FnOnce(&SkillsBackup) -> Result<(), AppError>,
    ) -> AppError {
        // Retain the pre-import snapshot before rollback can move files or panic.
        // A replacement helper's recovery tree may contain the remote snapshot.
        let recovery_container = self.temporary_dir.take().map(TempDir::keep);
        if let Err(rollback_error) = rollback(&self) {
            let recovery_path = self.backup_dir.clone();
            // This is a locally generated temporary path, never a remote URL.
            // A cancelled waiter may be unable to display the recovery message.
            log::error!("[Sync] Skills rollback failed. Recovery directory {recovery_path:?}");
            return localized(
                "sync.db_import_and_rollback_failed",
                format!("导入数据库失败: {db_error}; 同时回滚 Skills 失败: {rollback_error}; 导入前的 Skills 快照保留在 {}", recovery_path.display()),
                format!("Database import failed: {db_error}; skills rollback also failed: {rollback_error}; pre-import skills snapshot retained at {}", recovery_path.display()),
            );
        }
        if let Some(path) = recovery_container {
            cleanup_skills_transaction(&path, &RealSkillsFs);
        }
        db_error
    }
}

fn zip_dir_recursive(
    root: &Path,
    current: &Path,
    writer: &mut zip::ZipWriter<fs::File>,
    options: SimpleFileOptions,
    state: &mut ZipState,
) -> Result<(), AppError> {
    // The parent sorted canonical destinations. Recheck each one before entering it.
    require_archive_directory(current)?;
    // Bound the sort buffer by actual candidates. A directory with multiple aliases
    // keeps the first name in lexical order, as in the sorted depth-first walk.
    let mut directories = HashMap::<PathBuf, PathBuf>::new();
    let mut entries = Vec::new();
    for entry in fs::read_dir(current).map_err(|e| AppError::io(current, e))? {
        let entry = entry.map_err(|e| AppError::io(current, e))?;
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();

        if name_str.starts_with('.') {
            continue;
        }

        let real_path = match fs::canonicalize(&path) {
            Ok(p) if p.starts_with(root) => p,
            Ok(_) => {
                log::warn!(
                    "[WebDAV] Skipping symlink outside skills root: {}",
                    path.display()
                );
                continue;
            }
            // A link that does not resolve (dangling, or a target this process may not
            // open) cannot be archived. Falling through would open it as a file, and one
            // such entry would fail the whole upload, db.sql included (#9615).
            Err(error) if is_link(&path) => {
                log::warn!(
                    "[WebDAV] Skipping unresolvable link in skills: {}: {error}",
                    path.display()
                );
                continue;
            }
            Err(_) => path.clone(),
        };

        let metadata = fs::symlink_metadata(&real_path).map_err(|e| AppError::io(&real_path, e))?;
        if metadata.is_dir() {
            if state.visited.contains(&real_path) {
                continue;
            }
            let first = directories.entry(real_path).or_insert_with(|| path.clone());
            if path < *first {
                *first = path;
            }
        } else {
            // Reserve files immediately, including siblings waiting while we recurse.
            state.entries += 1;
            entries.push((path, real_path, false));
        }
        state
            .limits
            .check_entries(state.entries + directories.len())?;
    }
    entries.extend(
        directories
            .into_iter()
            .map(|(real, path)| (path, real, true)),
    );
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));

    for (path, real_path, is_dir) in entries {
        // A preceding subtree may already have reached this directory via a link.
        if is_dir {
            if !state.visited.insert(real_path.clone()) {
                continue;
            }
            state.entries += 1;
            state.limits.check_entries(state.entries)?;
        }
        // File aliases keep their own names while their contents come from real_path.
        // Directories keep canonical names to match traversal and deduplication.
        let archive_path = if is_dir { &real_path } else { &path };
        let rel = archive_path.strip_prefix(root).map_err(|e| {
            localized(
                "webdav.sync.zip_relative_path_failed",
                format!("生成 ZIP 相对路径失败: {e}"),
                format!("Failed to build relative ZIP path: {e}"),
            )
        })?;
        let rel_str = rel.to_string_lossy().replace('\\', "/");

        if is_dir {
            writer
                .add_directory(format!("{rel_str}/"), options)
                .map_err(|e| {
                    localized(
                        "webdav.sync.zip_add_directory_failed",
                        format!("写入 ZIP 目录失败: {e}"),
                        format!("Failed to write ZIP directory entry: {e}"),
                    )
                })?;
            zip_dir_recursive(root, &real_path, writer, options, state)?;
        } else {
            let (mut file, metadata) = open_regular_file(&real_path)?;
            check_expanded_size(state.total_bytes, metadata.len(), state.limits.max_bytes)?;
            let file_options = regular_file_zip_options(&metadata, options);
            writer.start_file(&rel_str, file_options).map_err(|e| {
                localized(
                    "webdav.sync.zip_start_file_failed",
                    format!("写入 ZIP 文件头失败: {e}"),
                    format!("Failed to start ZIP file entry: {e}"),
                )
            })?;
            copy_entry_with_total_limit(
                &mut file,
                writer,
                &mut state.total_bytes,
                state.limits.max_bytes,
                &real_path,
                |e| {
                    localized(
                        "webdav.sync.zip_write_file_failed",
                        format!("写入 ZIP 文件内容失败: {e}"),
                        format!("Failed to write ZIP file content: {e}"),
                    )
                },
            )?;
        }
    }
    Ok(())
}

fn require_regular_file(path: &Path, metadata: &fs::Metadata) -> Result<(), AppError> {
    if !metadata.is_file() {
        return Err(localized(
            "sync.skills_not_regular_file",
            format!("无法打包 Skills 中的特殊文件 {}", path.display()),
            format!("Cannot archive non-regular Skills file {}", path.display()),
        ));
    }
    Ok(())
}

fn require_archive_directory(path: &Path) -> Result<(), AppError> {
    let metadata = fs::symlink_metadata(path).map_err(|e| AppError::io(path, e))?;
    if !metadata.is_dir()
        || fs::canonicalize(path)
            .map_err(|e| AppError::io(path, e))?
            .as_path()
            != path
    {
        return Err(localized(
            "sync.skills_path_changed",
            "打包期间 Skills 文件路径发生变化，请重试。",
            "A Skills file path changed during archiving. Please retry.",
        ));
    }
    Ok(())
}

fn open_regular_file(path: &Path) -> Result<(fs::File, fs::Metadata), AppError> {
    // O_NOFOLLOW only guards the final component.
    require_archive_directory(path.parent().unwrap_or(path))?;
    let metadata = fs::symlink_metadata(path).map_err(|e| AppError::io(path, e))?;
    require_regular_file(path, &metadata)?;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // A FIFO or symlink could replace the resolved file after directory enumeration.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|e| AppError::io(path, e))?;
    let metadata = file.metadata().map_err(|e| AppError::io(path, e))?;
    require_regular_file(path, &metadata)?;
    Ok((file, metadata))
}

#[cfg(any(unix, test))]
fn sanitize_regular_file_unix_mode(raw_mode: u32) -> u32 {
    // Strip file-type bits and special privilege bits (setuid/setgid/sticky: 0o7000).
    let perms = raw_mode & 0o777;
    if perms == 0 {
        0o644
    } else if perms & 0o111 != 0 {
        (perms | 0o700) & 0o777
    } else {
        (perms | 0o600) & 0o666
    }
}

#[cfg(unix)]
fn regular_file_zip_options(
    metadata: &fs::Metadata,
    options: SimpleFileOptions,
) -> SimpleFileOptions {
    use std::os::unix::fs::PermissionsExt;
    options.unix_permissions(sanitize_regular_file_unix_mode(
        metadata.permissions().mode(),
    ))
}

#[cfg(not(unix))]
fn regular_file_zip_options(
    _metadata: &fs::Metadata,
    options: SimpleFileOptions,
) -> SimpleFileOptions {
    options
}

fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<(), AppError> {
    let mut visited = HashSet::new();
    copy_dir_recursive_inner(src, dest, &mut visited)
}

fn copy_dir_recursive_inner(
    src: &Path,
    dest: &Path,
    visited: &mut HashSet<PathBuf>,
) -> Result<(), AppError> {
    if !src.exists() {
        return Ok(());
    }
    if !mark_visited_dir(src, visited)? {
        log::warn!(
            "[WebDAV] Skipping already visited copy path: {}",
            src.display()
        );
        return Ok(());
    }
    fs::create_dir_all(dest).map_err(|e| AppError::io(dest, e))?;
    for entry in fs::read_dir(src).map_err(|e| AppError::io(src, e))? {
        let entry = entry.map_err(|e| AppError::io(src, e))?;
        let path = entry.path();
        let dest_path = dest.join(entry.file_name());
        // Same entries zip_dir_recursive leaves out: there is nothing to copy, and
        // failing here would fail every download at the pre-import backup.
        if is_link(&path) {
            if let Err(error) = fs::canonicalize(&path) {
                log::warn!(
                    "[WebDAV] Skipping unresolvable link in skills: {}: {error}",
                    path.display()
                );
                continue;
            }
        }
        let metadata = fs::metadata(&path).map_err(|e| AppError::io(&path, e))?;
        if metadata.is_dir() {
            copy_dir_recursive_inner(&path, &dest_path, visited)?;
        } else {
            require_regular_file(&path, &metadata)?;
            fs::copy(&path, &dest_path).map_err(|e| AppError::io(&dest_path, e))?;
        }
    }
    Ok(())
}

/// Whether the entry itself is a link: a symlink, or on Windows also a directory
/// junction (std reports both as symlinks).
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|metadata| metadata.file_type().is_symlink())
        .unwrap_or(false)
}

fn mark_visited_dir(path: &Path, visited: &mut HashSet<PathBuf>) -> Result<bool, AppError> {
    let canonical = fs::canonicalize(path).map_err(|e| AppError::io(path, e))?;
    Ok(visited.insert(canonical))
}

fn check_expanded_size(total: u64, incoming: u64, max_bytes: u64) -> Result<(), AppError> {
    if incoming > max_bytes.saturating_sub(total) {
        let limit = size_label(max_bytes);
        return Err(localized(
            "webdav.sync.skills_zip_too_large",
            format!("skills.zip 解压后体积超过上限（{limit}）"),
            format!("skills.zip extracted size exceeds limit ({limit})"),
        ));
    }
    Ok(())
}

fn copy_entry_with_total_limit<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    total_bytes: &mut u64,
    max_total_bytes: u64,
    path: &Path,
    write_error: impl Fn(std::io::Error) -> AppError,
) -> Result<(), AppError> {
    let mut buffer = [0u8; 16 * 1024];
    loop {
        // Metadata can be stale. Read at most one byte beyond the remaining budget.
        let remaining = max_total_bytes.saturating_sub(*total_bytes);
        let probe = remaining.saturating_add(1).min(buffer.len() as u64) as usize;
        let n = match reader.read(&mut buffer[..probe]) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(AppError::io(path, e)),
        };
        if n == 0 {
            break;
        }

        check_expanded_size(*total_bytes, n as u64, max_total_bytes)?;
        writer.write_all(&buffer[..n]).map_err(&write_error)?;
        *total_bytes += n as u64;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        copy_entry_with_total_limit, mark_visited_dir, zip_skills_dir, AppError, ArchiveLimits,
        SKILLS_LIMITS,
    };
    use std::collections::HashSet;
    use std::fs;
    use std::io::Cursor;
    use std::path::Path;
    use tempfile::tempdir;

    // Enter the recursive walk with the path that was queued before the directory changed.
    fn assert_queued_directory_rejected(root: &Path, queued: &Path) {
        let mut writer = zip::ZipWriter::new(tempfile::tempfile().unwrap());
        let mut state = super::ZipState {
            limits: SKILLS_LIMITS,
            visited: HashSet::from([root.to_owned(), queued.to_owned()]),
            entries: 1,
            total_bytes: 0,
        };
        let result = super::zip_dir_recursive(
            root,
            queued,
            &mut writer,
            super::SimpleFileOptions::default(),
            &mut state,
        );
        assert!(matches!(
            result,
            Err(AppError::Localized {
                key: "sync.skills_path_changed",
                ..
            })
        ));
        assert_eq!(state.total_bytes, 0);
    }

    #[test]
    fn upload_rejects_a_queued_directory_replaced_by_a_file() {
        let temp = tempdir().unwrap();
        let root = fs::canonicalize(temp.path()).unwrap();
        let queued = root.join("queued");
        fs::create_dir(&queued).unwrap();
        fs::remove_dir(&queued).unwrap();
        fs::write(&queued, b"changed").unwrap();
        assert_queued_directory_rejected(&root, &queued);
    }

    #[test]
    fn upload_distinguishes_first_use_from_a_missing_skills_store() {
        let db = crate::database::Database::memory().unwrap();
        let temp = tempdir().unwrap();
        let source = temp.path().join("skills");
        let empty = super::zip_skills_ssot(&db, &source).unwrap();
        assert!(zip::ZipArchive::new(Cursor::new(&empty))
            .unwrap()
            .is_empty());
        assert!(!source.exists());

        // Disabled in every app still means installed in the source directory.
        let skill = crate::app_config::InstalledSkill {
            id: "local:example".into(),
            name: "Example".into(),
            description: None,
            directory: "example".into(),
            repo_host: None,
            repo_owner: None,
            repo_name: None,
            repo_branch: None,
            readme_url: None,
            apps: Default::default(),
            installed_at: 1,
            content_hash: None,
            updated_at: 0,
        };
        db.save_skill(&skill).unwrap();
        assert!(matches!(
            super::zip_skills_ssot(&db, &source),
            Err(AppError::Localized {
                key: "sync.skills_directory_missing",
                ..
            })
        ));
        assert!(!source.exists());
        assert!(db.get_installed_skill(&skill.id).unwrap().is_some());

        db.delete_skill(&skill.id).unwrap();
        fs::create_dir(&source).unwrap();
        assert_eq!(super::zip_skills_ssot(&db, &source).unwrap(), empty);
        // Files in an existing store are archived even without database rows.
        fs::write(source.join("existing"), b"kept").unwrap();
        let raw = super::zip_skills_ssot(&db, &source).unwrap();
        assert_eq!(zip::ZipArchive::new(Cursor::new(raw)).unwrap().len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn upload_does_not_treat_a_dangling_store_link_as_first_use() {
        let db = crate::database::Database::memory().unwrap();
        let temp = tempdir().unwrap();
        let source = temp.path().join("skills");
        std::os::unix::fs::symlink("gone", &source).unwrap();
        assert!(matches!(
            super::zip_skills_ssot(&db, &source),
            Err(AppError::Localized {
                key: "webdav.sync.skills_ssot_dir_failed",
                ..
            })
        ));
        assert!(fs::symlink_metadata(&source).unwrap().is_symlink());
        assert!(!temp.path().join("gone").exists());
    }

    #[test]
    fn upload_counts_directories_and_files_and_accumulates_bytes_across_subtrees() {
        let source = tempdir().unwrap();
        let root = source.path();
        fs::create_dir(root.join("nested")).unwrap();
        fs::write(root.join("a"), vec![1; 512]).unwrap();
        fs::write(root.join("nested/b"), vec![2; 512]).unwrap();
        fs::write(root.join(".ignored"), vec![3; 1025]).unwrap();
        let limits = ArchiveLimits {
            max_entries: 3,
            max_bytes: 1024,
        };
        let raw = zip_skills_dir(Some(root), limits).unwrap();
        assert_eq!(raw, zip_skills_dir(Some(root), limits).unwrap());
        let archive = zip::ZipArchive::new(Cursor::new(raw)).unwrap();
        assert_eq!(archive.len(), 3);
        assert!(matches!(
            zip_skills_dir(
                Some(root),
                ArchiveLimits {
                    max_entries: 2,
                    ..limits
                }
            ),
            Err(AppError::Localized {
                key: "webdav.sync.skills_zip_too_many_entries",
                ..
            })
        ));
        fs::write(root.join("nested/b"), vec![2; 513]).unwrap();
        assert!(matches!(
            zip_skills_dir(Some(root), limits),
            Err(AppError::Localized {
                key: "webdav.sync.skills_zip_too_large",
                ..
            })
        ));
        assert_eq!(fs::read(root.join("nested/b")).unwrap(), vec![2; 513]);
    }

    #[test]
    fn upload_checks_finished_zip_size_including_the_central_directory() {
        let source = tempdir().unwrap();
        fs::write(source.path().join("empty"), []).unwrap();
        let raw = zip_skills_dir(Some(source.path()), SKILLS_LIMITS).unwrap();
        let size = raw.len() as u64;
        let limits = ArchiveLimits {
            max_entries: 1,
            max_bytes: size,
        };
        assert_eq!(zip_skills_dir(Some(source.path()), limits).unwrap(), raw);
        assert!(matches!(
            zip_skills_dir(
                Some(source.path()),
                ArchiveLimits {
                    max_bytes: size - 1,
                    ..limits
                }
            ),
            Err(AppError::Localized {
                key: "sync.artifact_too_large",
                ..
            })
        ));
    }

    #[cfg(unix)]
    mod zip_symlinks {
        use super::*;
        use std::io::Read;
        use std::os::unix::fs::symlink;

        fn archive_dir(source: &Path) -> zip::ZipArchive<Cursor<Vec<u8>>> {
            zip::ZipArchive::new(Cursor::new(
                zip_skills_dir(Some(source), SKILLS_LIMITS).unwrap(),
            ))
            .unwrap()
        }

        #[test]
        fn upload_charges_file_aliases_but_skips_duplicate_directories_and_broken_links() {
            let source = tempdir().unwrap();
            let root = source.path();
            fs::create_dir(root.join("target")).unwrap();
            fs::write(root.join("target/file"), vec![0; 512]).unwrap();
            symlink("target", root.join("alias")).unwrap();
            symlink("file", root.join("target/alias")).unwrap();
            symlink("gone", root.join("broken")).unwrap();
            let limits = ArchiveLimits {
                max_entries: 3,
                max_bytes: 1024,
            };
            assert!(zip_skills_dir(Some(root), limits).is_ok());
            assert!(matches!(
                zip_skills_dir(
                    Some(root),
                    ArchiveLimits {
                        max_bytes: 1023,
                        ..limits
                    }
                ),
                Err(AppError::Localized {
                    key: "webdav.sync.skills_zip_too_large",
                    ..
                })
            ));
        }

        #[test]
        fn upload_preserves_sorted_traversal_when_a_subtree_reaches_a_sibling_first() {
            let source = tempdir().unwrap();
            let root = source.path();
            fs::create_dir(root.join("a")).unwrap();
            fs::create_dir(root.join("z")).unwrap();
            fs::write(root.join("middle"), b"m").unwrap();
            fs::write(root.join("z/file"), b"z").unwrap();
            symlink("../z", root.join("a/link")).unwrap();
            let limits = ArchiveLimits {
                max_entries: 4,
                max_bytes: 1024,
            };
            let raw = zip_skills_dir(Some(root), limits).unwrap();
            let mut archive = zip::ZipArchive::new(Cursor::new(raw)).unwrap();
            let names: Vec<_> = (0..archive.len())
                .map(|index| archive.by_index(index).unwrap().name().to_owned())
                .collect();
            assert_eq!(names, ["a/", "z/", "z/file", "middle"]);
        }

        #[test]
        fn upload_rejects_a_queued_directory_redirected_to_a_sibling() {
            let temp = tempdir().unwrap();
            let root = fs::canonicalize(temp.path()).unwrap();
            let queued = root.join("a");
            let sibling = root.join("b");
            fs::create_dir_all(queued.join("child")).unwrap();
            fs::create_dir_all(sibling.join("child")).unwrap();
            fs::write(sibling.join("child/file"), b"belongs to b").unwrap();
            fs::rename(&queued, root.join("previous")).unwrap();
            symlink(&sibling, &queued).unwrap();
            assert_queued_directory_rejected(&root, &queued);
            // The leaf is a real directory here, only its parent was redirected.
            assert_queued_directory_rejected(&root, &queued.join("child"));
        }

        #[test]
        fn upload_rechecks_the_resolved_parent_before_opening_a_queued_file() {
            let temp = tempdir().unwrap();
            let root = temp.path().join("skills");
            let parent = root.join("child");
            let outside = temp.path().join("outside");
            fs::create_dir_all(&parent).unwrap();
            fs::create_dir(&outside).unwrap();
            fs::write(parent.join("file"), b"inside").unwrap();
            fs::write(outside.join("file"), b"outside").unwrap();
            let queued = fs::canonicalize(parent.join("file")).unwrap();
            fs::rename(&parent, root.join("old")).unwrap();
            symlink(&outside, &parent).unwrap();
            assert!(matches!(
                super::super::open_regular_file(&queued),
                Err(AppError::Localized {
                    key: "sync.skills_path_changed",
                    ..
                })
            ));
        }

        #[test]
        fn upload_rejects_fifos_and_aliases_without_reading_them() {
            use std::os::unix::ffi::OsStrExt;
            let source = tempdir().unwrap();
            let path = source.path().join(".pipe");
            let fifo = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
            // SAFETY: fifo is a live NUL-terminated path inside this test's private directory.
            assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
            let visible = source.path().join("visible");
            symlink(".pipe", &visible).unwrap();
            let backup = tempdir().unwrap();
            assert!(matches!(
                super::super::copy_dir_recursive(source.path(), backup.path()),
                Err(AppError::Localized {
                    key: "sync.skills_not_regular_file",
                    ..
                })
            ));
            for alias in [true, false] {
                if !alias {
                    fs::remove_file(&visible).unwrap();
                    fs::rename(&path, &visible).unwrap();
                }
                assert!(matches!(
                    zip_skills_dir(Some(source.path()), SKILLS_LIMITS),
                    Err(AppError::Localized {
                        key: "sync.skills_not_regular_file",
                        ..
                    })
                ));
            }
        }

        #[test]
        fn zip_preserves_file_symlink_names_and_contents() {
            let temp = tempdir().unwrap();
            let source = temp.path().join("skills");
            let skill = source.join("example");
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("AGENTS.md"), "shared instructions").unwrap();
            // Cover aliases sorted both before and after the target file.
            for name in ["00-alias.md", "CLAUDE.md", "GEMINI.md"] {
                symlink("AGENTS.md", skill.join(name)).unwrap();
            }

            let mut archive = archive_dir(&source);
            assert_eq!(archive.len(), 5);
            for name in ["00-alias.md", "AGENTS.md", "CLAUDE.md", "GEMINI.md"] {
                let mut entry = archive.by_name(&format!("example/{name}")).unwrap();
                let mut content = String::new();
                entry.read_to_string(&mut content).unwrap();
                assert_eq!(content, "shared instructions");
                assert!(!entry.is_symlink());
            }
        }

        #[test]
        fn zip_skips_file_symlinks_outside_root() {
            let temp = tempdir().unwrap();
            let source = temp.path().join("skills");
            fs::create_dir(&source).unwrap();
            fs::write(source.join("inside.md"), "included").unwrap();
            fs::write(temp.path().join("outside.md"), "excluded").unwrap();
            symlink("../outside.md", source.join("outside.md")).unwrap();

            let mut archive = archive_dir(&source);
            assert_eq!(archive.len(), 1);
            assert_eq!(archive.by_index(0).unwrap().name(), "inside.md");
        }

        #[test]
        fn zip_keeps_canonical_directory_names_and_skips_cycles() {
            let temp = tempdir().unwrap();
            let source = temp.path().join("skills");
            let target = source.join("target");
            fs::create_dir_all(&target).unwrap();
            fs::write(target.join("AGENTS.md"), "instructions").unwrap();
            symlink("target", source.join("alias")).unwrap();
            symlink("..", target.join("loop")).unwrap();

            let mut archive = archive_dir(&source);
            assert_eq!(archive.len(), 2);
            assert!(archive.by_name("target/").unwrap().is_dir());
            let mut content = String::new();
            archive
                .by_name("target/AGENTS.md")
                .unwrap()
                .read_to_string(&mut content)
                .unwrap();
            assert_eq!(content, "instructions");
        }

        /// #9615: a link that does not resolve used to be opened as a file, and that
        /// one error failed the whole upload.
        #[test]
        fn zip_skips_links_that_do_not_resolve() {
            let temp = tempdir().unwrap();
            let source = temp.path().join("skills");
            let skill = source.join("example");
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), "kept").unwrap();
            // One at the top level (a skill installed as a link), one inside a skill.
            symlink("../missing-skill", source.join("broken")).unwrap();
            symlink("missing.md", skill.join("gone.md")).unwrap();

            let mut archive = archive_dir(&source);
            let names: Vec<String> = (0..archive.len())
                .map(|index| archive.by_index(index).unwrap().name().to_string())
                .collect();
            assert_eq!(names, ["example/", "example/SKILL.md"]);
        }

        #[test]
        fn copy_skips_links_that_do_not_resolve() {
            let temp = tempdir().unwrap();
            let source = temp.path().join("skills");
            let skill = source.join("example");
            fs::create_dir_all(&skill).unwrap();
            fs::write(skill.join("SKILL.md"), "kept").unwrap();
            symlink("../missing-skill", source.join("broken")).unwrap();
            symlink("missing.md", skill.join("gone.md")).unwrap();

            let backup = temp.path().join("backup");
            super::super::copy_dir_recursive(&source, &backup).unwrap();

            assert_eq!(
                fs::read_to_string(backup.join("example/SKILL.md")).unwrap(),
                "kept"
            );
            assert!(fs::symlink_metadata(backup.join("broken")).is_err());
            assert!(fs::symlink_metadata(backup.join("example/gone.md")).is_err());
        }
    }

    #[test]
    fn mark_visited_dir_tracks_canonical_duplicates() {
        let temp = tempdir().expect("tempdir");
        let dir = temp.path().join("skills");
        std::fs::create_dir_all(&dir).expect("create dir");

        let mut visited = HashSet::new();
        assert!(mark_visited_dir(&dir, &mut visited).expect("first visit"));
        assert!(!mark_visited_dir(&dir, &mut visited).expect("second visit"));
    }

    #[test]
    fn copy_entry_with_total_limit_rejects_oversized_stream_before_write() {
        let mut reader = Cursor::new(vec![1u8; 16]);
        let mut writer = Vec::new();
        let mut total_bytes = 0u64;

        let err = copy_entry_with_total_limit(
            &mut reader,
            &mut writer,
            &mut total_bytes,
            8,
            Path::new("skills-extracted/file.bin"),
            |e| AppError::io("skills-extracted/file.bin", e),
        )
        .expect_err("stream larger than limit should be rejected");
        assert!(
            err.to_string().contains("too large") || err.to_string().contains("超过"),
            "unexpected error: {err}"
        );
        assert_eq!(
            writer.len(),
            0,
            "should not write when the first chunk exceeds limit"
        );
        assert_eq!(reader.position(), 9);
        assert_eq!(total_bytes, 0);
    }

    #[test]
    fn cumulative_copy_checks_actual_stream_bytes_even_after_a_full_chunk() {
        let mut reader = Cursor::new(vec![1; 16 * 1024 + 10]);
        let mut writer = Vec::new();
        let mut total = 7;
        let cap = 7 + 16 * 1024 + 2;
        let result = copy_entry_with_total_limit(
            &mut reader,
            &mut writer,
            &mut total,
            cap,
            Path::new("file"),
            |e| AppError::io("file", e),
        );
        assert!(matches!(
            result,
            Err(AppError::Localized {
                key: "webdav.sync.skills_zip_too_large",
                ..
            })
        ));
        assert_eq!(reader.position(), cap - 7 + 1);
        assert_eq!(writer.len(), 16 * 1024);
        assert_eq!(total, 7 + writer.len() as u64);
    }

    #[derive(Default)]
    struct FaultySkillsFs {
        rename_calls: std::cell::Cell<usize>,
        fail_renames: Vec<usize>,
        fail_copy: bool,
        fail_cleanup: bool,
        panic_on_install: bool,
        create_conflict_on_install: bool,
    }

    impl super::SkillsFs for FaultySkillsFs {
        fn copy_dir(
            &self,
            source: &Path,
            destination: &Path,
        ) -> Result<(), crate::error::AppError> {
            if self.fail_copy {
                std::fs::create_dir_all(destination).unwrap();
                std::fs::write(destination.join("partial.txt"), "partial").unwrap();
                return Err(crate::error::AppError::io(
                    destination,
                    std::io::Error::other("injected stage copy failure"),
                ));
            }
            super::copy_dir_recursive(source, destination)
        }

        fn rename(&self, source: &Path, destination: &Path) -> std::io::Result<()> {
            let call = self.rename_calls.get() + 1;
            self.rename_calls.set(call);
            if call == 2 {
                assert!(
                    !self.panic_on_install,
                    "injected panic after moving live skills"
                );
                if self.create_conflict_on_install {
                    std::fs::create_dir_all(destination)?;
                    std::fs::write(destination.join("concurrent.txt"), "concurrent")?;
                }
            }
            if self.fail_renames.contains(&call) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("injected rename failure {call}"),
                ));
            }
            std::fs::rename(source, destination)
        }

        fn remove_dir_all(&self, path: &Path) -> std::io::Result<()> {
            if self.fail_cleanup {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "injected cleanup failure",
                ));
            }
            std::fs::remove_dir_all(path)
        }
    }

    struct RestoreFixture {
        root: tempfile::TempDir,
        source: std::path::PathBuf,
        live: std::path::PathBuf,
    }

    impl RestoreFixture {
        fn new() -> Self {
            let root = tempdir().unwrap();
            let source = root.path().join("source");
            let live = root.path().join("skills");
            std::fs::create_dir(&source).unwrap();
            std::fs::write(source.join("remote.txt"), "remote skills").unwrap();
            std::fs::create_dir(&live).unwrap();
            std::fs::write(live.join("original.txt"), "original skills").unwrap();
            Self { root, source, live }
        }

        fn transactions(&self) -> Vec<std::path::PathBuf> {
            std::fs::read_dir(self.root.path())
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with(".skills-restore-")
                })
                .collect()
        }

        fn assert_original(&self) {
            assert_eq!(
                std::fs::read_to_string(self.live.join("original.txt")).unwrap(),
                "original skills"
            );
            assert!(!self.live.join("remote.txt").exists());
        }

        fn backup(&self) -> super::SkillsBackup {
            let tmp = tempdir().unwrap();
            let backup_dir = tmp.path().join("skills-backup");
            super::copy_dir_recursive(&self.live, &backup_dir).unwrap();
            super::SkillsBackup {
                temporary_dir: Some(tmp),
                backup_dir,
                ssot_path: self.live.clone(),
                existed: true,
            }
        }
    }

    #[test]
    fn skills_restore_staging_failure_keeps_live_and_cleans_partial_stage() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            fail_copy: true,
            ..Default::default()
        };
        let error = super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations)
            .unwrap_err();
        assert!(error.to_string().contains("injected stage copy failure"));
        fixture.assert_original();
        assert_eq!(operations.rename_calls.get(), 0);
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_restore_first_rename_failure_keeps_live_and_reports_both_paths() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            fail_renames: vec![1],
            ..Default::default()
        };
        let error = super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations)
            .unwrap_err()
            .to_string();
        fixture.assert_original();
        assert!(error.contains(&fixture.live.display().to_string()));
        assert!(error.contains("previous"));
        assert!(error.contains("injected rename failure 1"));
        assert_eq!(operations.rename_calls.get(), 1);
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_restore_install_failure_rolls_back_original() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            fail_renames: vec![2],
            ..Default::default()
        };
        let error = super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations)
            .unwrap_err();
        assert!(error.to_string().contains("injected rename failure 2"));
        fixture.assert_original();
        assert_eq!(operations.rename_calls.get(), 3);
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_restore_failed_rollback_retains_original_across_retry() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            fail_renames: vec![2, 3],
            ..Default::default()
        };
        let error = super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations)
            .unwrap_err()
            .to_string();
        let transactions = fixture.transactions();
        assert_eq!(transactions.len(), 1);
        let recovery = transactions[0].join("previous");
        assert!(error.contains(&recovery.display().to_string()));
        assert!(error.contains("injected rename failure 2"));
        assert!(error.contains("injected rename failure 3"));
        assert!(!fixture.live.exists());
        assert_eq!(
            std::fs::read_to_string(recovery.join("original.txt")).unwrap(),
            "original skills"
        );
        // get_ssot_dir recreates an absent live directory on the next attempt.
        std::fs::create_dir(&fixture.live).unwrap();
        std::fs::write(fixture.live.join("partial.txt"), "partial").unwrap();
        let failure = FaultySkillsFs {
            fail_copy: true,
            ..Default::default()
        };
        assert!(super::replace_skills_dir(Some(&fixture.source), &fixture.live, &failure).is_err());
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(recovery.join("original.txt")).unwrap(),
            "original skills"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.live.join("remote.txt")).unwrap(),
            "remote skills"
        );
    }

    #[test]
    fn skills_restore_conflicting_live_path_is_not_deleted_during_rollback() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            create_conflict_on_install: true,
            ..Default::default()
        };
        assert!(
            super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations).is_err()
        );
        assert_eq!(
            std::fs::read_to_string(fixture.live.join("concurrent.txt")).unwrap(),
            "concurrent"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.transactions()[0].join("previous/original.txt"))
                .unwrap(),
            "original skills"
        );
    }

    #[test]
    fn skills_restore_unwind_after_live_move_does_not_delete_original() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            panic_on_install: true,
            ..Default::default()
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations)
        }));
        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(fixture.transactions()[0].join("previous/original.txt"))
                .unwrap(),
            "original skills"
        );
    }

    #[test]
    fn skills_restore_successful_install_cleanup_failure_still_succeeds() {
        let fixture = RestoreFixture::new();
        let operations = FaultySkillsFs {
            fail_cleanup: true,
            ..Default::default()
        };
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations).unwrap();
        assert_eq!(
            std::fs::read_to_string(fixture.live.join("remote.txt")).unwrap(),
            "remote skills"
        );
        assert_eq!(fixture.transactions().len(), 1);
    }

    #[test]
    fn skills_restore_never_touches_legacy_backup() {
        let fixture = RestoreFixture::new();
        let legacy = fixture.live.with_extension("bak");
        std::fs::create_dir(&legacy).unwrap();
        std::fs::write(legacy.join("only-copy.txt"), "recover me").unwrap();
        // An open handle can also prevent cleanup on Windows; no operation should
        // address this backup, regardless of platform-specific sharing semantics.
        let _held_file = std::fs::File::open(legacy.join("only-copy.txt")).unwrap();
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(legacy.join("only-copy.txt")).unwrap(),
            "recover me"
        );
    }

    #[test]
    fn skills_restore_missing_or_file_source_does_not_replace_live() {
        let fixture = RestoreFixture::new();
        for source in [
            fixture.root.path().join("missing"),
            fixture.source.join("remote.txt"),
        ] {
            assert!(
                super::replace_skills_dir(Some(&source), &fixture.live, &super::RealSkillsFs)
                    .is_err()
            );
            fixture.assert_original();
        }
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_restore_supports_absent_live_and_absent_snapshot() {
        let fixture = RestoreFixture::new();
        std::fs::remove_dir_all(&fixture.live).unwrap();
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        assert!(fixture.live.join("remote.txt").exists());
        super::replace_skills_dir(None, &fixture.live, &super::RealSkillsFs).unwrap();
        assert!(!fixture.live.exists());
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_restore_failed_install_without_live_leaves_no_live() {
        let fixture = RestoreFixture::new();
        std::fs::remove_dir_all(&fixture.live).unwrap();
        let operations = FaultySkillsFs {
            fail_renames: vec![1],
            ..Default::default()
        };
        assert!(
            super::replace_skills_dir(Some(&fixture.source), &fixture.live, &operations).is_err()
        );
        assert!(!fixture.live.exists());
        assert!(fixture.transactions().is_empty());
    }

    #[test]
    fn skills_import_rollback_success_restores_snapshot_and_returns_database_error() {
        let fixture = RestoreFixture::new();
        let backup = fixture.backup();
        let temporary_backup = backup.temporary_dir.as_ref().unwrap().path().to_path_buf();
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        let error = backup.rollback_after_import_error(crate::error::AppError::Message(
            "database import failed".into(),
        ));
        assert_eq!(error.to_string(), "database import failed");
        fixture.assert_original();
        assert!(!temporary_backup.exists());
    }

    #[test]
    fn skills_import_failed_rollback_preserves_pre_import_snapshot_after_drop() {
        let fixture = RestoreFixture::new();
        let backup = fixture.backup();
        let original_snapshot = backup.backup_dir.clone();
        let temporary_backup = backup.temporary_dir.as_ref().unwrap().path().to_path_buf();
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        let operations = FaultySkillsFs {
            fail_renames: vec![2, 3],
            ..Default::default()
        };
        let error = backup
            .rollback_after_import_error_with(
                crate::error::AppError::Message("database import failed".into()),
                |backup| {
                    super::replace_skills_dir(
                        Some(&backup.backup_dir),
                        &backup.ssot_path,
                        &operations,
                    )
                },
            )
            .to_string();
        assert!(error.contains("database import failed"));
        assert!(error.contains(&original_snapshot.display().to_string()));
        assert!(error.contains("pre-import"));
        assert_eq!(
            std::fs::read_to_string(original_snapshot.join("original.txt")).unwrap(),
            "original skills"
        );
        // The helper's recovery tree is the remote snapshot, not the original one.
        assert_eq!(
            std::fs::read_to_string(fixture.transactions()[0].join("previous/remote.txt")).unwrap(),
            "remote skills"
        );
        std::fs::remove_dir_all(temporary_backup).unwrap();
    }
    #[test]
    fn skills_import_rollback_unwind_preserves_pre_import_snapshot() {
        let fixture = RestoreFixture::new();
        let backup = fixture.backup();
        let original_snapshot = backup.backup_dir.clone();
        let temporary_backup = backup.temporary_dir.as_ref().unwrap().path().to_path_buf();
        super::replace_skills_dir(Some(&fixture.source), &fixture.live, &super::RealSkillsFs)
            .unwrap();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            backup.rollback_after_import_error_with(
                crate::error::AppError::Message("database import failed".into()),
                |_| panic!("injected rollback panic"),
            )
        }));
        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(original_snapshot.join("original.txt")).unwrap(),
            "original skills"
        );
        std::fs::remove_dir_all(temporary_backup).unwrap();
    }

    #[test]
    fn sanitize_regular_file_unix_mode_strips_special_bits_and_preserves_exec() {
        assert_eq!(super::sanitize_regular_file_unix_mode(0), 0o644);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100000), 0o644);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100644), 0o644);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100444), 0o644);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100755), 0o755);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100750), 0o750);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o100111), 0o711);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o104755), 0o755);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o106755), 0o755);
        assert_eq!(super::sanitize_regular_file_unix_mode(0o101755), 0o755);
    }

    #[cfg(unix)]
    mod zip_unix_permissions {
        use super::super::{restore_skills_zip_with_ssot, zip_skills_dir, SKILLS_LIMITS};
        use std::fs;
        use std::io::{Cursor, Write};
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        use std::path::Path;
        use tempfile::tempdir;
        use zip::write::SimpleFileOptions;
        use zip::ZipArchive;

        fn effective_umask(dir: &Path) -> u32 {
            let probe = dir.join(".umask-probe");
            let _file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o777)
                .open(&probe)
                .unwrap();
            let probe_mode = fs::metadata(&probe).unwrap().permissions().mode() & 0o777;
            fs::remove_file(&probe).unwrap();
            0o777 & !probe_mode
        }

        #[test]
        fn skills_zip_roundtrip_preserves_executable_script_and_non_executable_doc() {
            let temp = tempdir().unwrap();
            let umask = effective_umask(temp.path());
            let src_ssot = temp.path().join("src-skills");
            let scripts_dir = src_ssot.join("my-skill/scripts");
            fs::create_dir_all(&scripts_dir).unwrap();

            let script_path = scripts_dir.join("check.sh");
            fs::write(&script_path, "#!/bin/sh\necho ok\n").unwrap();
            fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).unwrap();

            let doc_path = src_ssot.join("my-skill/SKILL.md");
            fs::write(&doc_path, "# My Skill\n").unwrap();
            fs::set_permissions(&doc_path, fs::Permissions::from_mode(0o644)).unwrap();

            let raw = zip_skills_dir(Some(&src_ssot), SKILLS_LIMITS).unwrap();

            let dst_ssot = temp.path().join("dst-skills");
            restore_skills_zip_with_ssot(&raw, || Ok(dst_ssot.clone())).unwrap();

            let restored_script_mode = fs::metadata(dst_ssot.join("my-skill/scripts/check.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;
            let restored_doc_mode = fs::metadata(dst_ssot.join("my-skill/SKILL.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;

            assert_eq!(restored_script_mode, 0o755 & !umask);
            assert_eq!(restored_doc_mode, 0o644 & !umask);
        }

        #[test]
        fn skills_zip_strips_setuid_and_setgid_bits_on_zip_and_restore() {
            let temp = tempdir().unwrap();
            let umask = effective_umask(temp.path());
            let zip_path = temp.path().join("crafted.zip");
            {
                let file = fs::File::create(&zip_path).unwrap();
                let mut writer = zip::ZipWriter::new(file);
                let setuid_opts = SimpleFileOptions::default().unix_permissions(0o6755);
                writer
                    .start_file("my-skill/scripts/priv.sh", setuid_opts)
                    .unwrap();
                writer.write_all(b"#!/bin/sh\n").unwrap();

                let default_opts = SimpleFileOptions::default();
                writer
                    .start_file("my-skill/SKILL.md", default_opts)
                    .unwrap();
                writer.write_all(b"# Doc\n").unwrap();

                writer
                    .add_symlink(
                        "my-skill/alias.md",
                        "SKILL.md",
                        SimpleFileOptions::default().unix_permissions(0o120777),
                    )
                    .unwrap();
                writer.finish().unwrap();
            }

            let dst_ssot = temp.path().join("dst-skills");
            let raw = fs::read(&zip_path).unwrap();
            restore_skills_zip_with_ssot(&raw, || Ok(dst_ssot.clone())).unwrap();

            let priv_mode = fs::metadata(dst_ssot.join("my-skill/scripts/priv.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;
            let doc_mode = fs::metadata(dst_ssot.join("my-skill/SKILL.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;
            let symlink_entry_mode = fs::metadata(dst_ssot.join("my-skill/alias.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777;

            assert_eq!(
                priv_mode,
                0o755 & !umask,
                "setuid/setgid bits must be stripped and constrained by umask"
            );
            assert_eq!(
                doc_mode & 0o111,
                0,
                "entries without exec bit stay non-exec"
            );
            assert_eq!(
                symlink_entry_mode,
                0o644 & !umask,
                "symlink entries extracted as regular files must not inherit 0777 exec bits"
            );
        }

        #[test]
        fn skills_zip_restore_respects_process_umask_and_duplicate_entries() {
            let temp = tempdir().unwrap();
            let umask = effective_umask(temp.path());
            if let Ok(expected_octal) = std::env::var("CC_SWITCH_TEST_EXPECTED_UMASK") {
                let expected = u32::from_str_radix(&expected_octal, 8).unwrap();
                assert_eq!(umask, expected, "child process umask mismatch");
            }
            let src_ssot = temp.path().join("src-skills");
            let skill_dir = src_ssot.join("umask-skill");
            fs::create_dir_all(skill_dir.join("scripts")).unwrap();

            let cases = [
                ("scripts/exec_world_writable.sh", 0o777, "#!/bin/sh\n"),
                ("scripts/exec_group_writable.sh", 0o775, "#!/bin/sh\n"),
                ("doc_world_writable.md", 0o666, "# Doc\n"),
                ("doc_group_writable.md", 0o664, "# Doc\n"),
            ];
            for (rel_path, src_mode, content) in cases {
                let full_path = skill_dir.join(rel_path);
                fs::write(&full_path, content).unwrap();
                fs::set_permissions(&full_path, fs::Permissions::from_mode(src_mode)).unwrap();
            }

            let raw = zip_skills_dir(Some(&src_ssot), SKILLS_LIMITS).unwrap();
            {
                let mut archive = ZipArchive::new(Cursor::new(raw.as_slice())).unwrap();
                for (rel_path, expected_archive_mode, _) in cases {
                    let entry_name = format!("umask-skill/{rel_path}");
                    let entry = archive.by_name(&entry_name).unwrap();
                    assert_eq!(entry.unix_mode().unwrap() & 0o7777, expected_archive_mode);
                }
            }

            let dst_ssot = temp.path().join("dst-skills");
            restore_skills_zip_with_ssot(&raw, || Ok(dst_ssot.clone())).unwrap();

            for (rel_path, src_mode, _) in cases {
                let restored_mode = fs::metadata(dst_ssot.join("umask-skill").join(rel_path))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o7777;
                assert_eq!(
                    restored_mode,
                    src_mode & !umask,
                    "{rel_path} (source {src_mode:#o}) must honor process umask {umask:#o}"
                );
                assert_eq!(
                    restored_mode & umask,
                    0,
                    "{rel_path} must not retain bits masked by process umask {umask:#o}"
                );
            }

            // Entries resolving to the same enclosed_name must apply the later entry's mode (masked by umask).
            let dup_zip = temp.path().join("duplicate-entries.zip");
            {
                let file = fs::File::create(&dup_zip).unwrap();
                let mut writer = zip::ZipWriter::new(file);
                writer
                    .start_file(
                        "dup-skill/./scripts/promoted.sh",
                        SimpleFileOptions::default().unix_permissions(0o644),
                    )
                    .unwrap();
                writer.write_all(b"old\n").unwrap();
                writer
                    .start_file(
                        "dup-skill/scripts/promoted.sh",
                        SimpleFileOptions::default().unix_permissions(0o777),
                    )
                    .unwrap();
                writer.write_all(b"#!/bin/sh\necho new\n").unwrap();

                writer
                    .start_file(
                        "dup-skill/./demoted.txt",
                        SimpleFileOptions::default().unix_permissions(0o755),
                    )
                    .unwrap();
                writer.write_all(b"#!/bin/sh\n").unwrap();
                writer
                    .start_file(
                        "dup-skill/demoted.txt",
                        SimpleFileOptions::default().unix_permissions(0o666),
                    )
                    .unwrap();
                writer.write_all(b"plain text\n").unwrap();
                writer.finish().unwrap();
            }

            let dup_dst = temp.path().join("dst-dup-skills");
            let dup_raw = fs::read(&dup_zip).unwrap();
            restore_skills_zip_with_ssot(&dup_raw, || Ok(dup_dst.clone())).unwrap();

            let promoted_path = dup_dst.join("dup-skill/scripts/promoted.sh");
            assert_eq!(
                fs::read_to_string(&promoted_path).unwrap(),
                "#!/bin/sh\necho new\n"
            );
            assert_eq!(
                fs::metadata(&promoted_path).unwrap().permissions().mode() & 0o7777,
                0o777 & !umask
            );

            let demoted_path = dup_dst.join("dup-skill/demoted.txt");
            assert_eq!(fs::read_to_string(&demoted_path).unwrap(), "plain text\n");
            assert_eq!(
                fs::metadata(&demoted_path).unwrap().permissions().mode() & 0o7777,
                0o666 & !umask
            );
        }

        #[test]
        fn skills_zip_restore_honors_explicit_umasks_022_002_077() {
            let test_exe = std::env::current_exe().unwrap();
            // libtest omits the crate name and exits successfully even for zero matches.
            let (_, module) = module_path!().split_once("::").unwrap();
            let target_test = format!(
                "{module}::skills_zip_restore_respects_process_umask_and_duplicate_entries"
            );
            for mask in ["022", "002", "077"] {
                let output = std::process::Command::new("sh")
                    .arg("-c")
                    .arg("umask \"$1\" && exec \"$2\" --exact \"$3\" --nocapture")
                    .arg("sh")
                    .arg(mask)
                    .arg(&test_exe)
                    .arg(&target_test)
                    .env("CC_SWITCH_TEST_EXPECTED_UMASK", mask)
                    .output()
                    .unwrap();
                assert!(
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout).contains("1 passed"),
                    "umask {mask} subtest failed:\nstdout: {}\nstderr: {}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
}
