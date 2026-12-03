use std::{
    fs::{self, File},
    io,
    path::{Path, PathBuf},
};

const TARGET_EXISTS: &str = "所选文件夹下已有 Codex 目录，请选择其他位置。";

pub(crate) fn copy_installation(
    executable: &Path,
    destination: &Path,
    codex_home: &Path,
    validate: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<PathBuf, String> {
    if !executable.is_absolute() || !destination.is_absolute() {
        return Err("请选择完整的 Codex 程序和目标文件夹路径。".into());
    }
    let executable = fs::canonicalize(executable).map_err(|_| "无法访问 Codex 程序。")?;
    let source = executable
        .parent()
        .filter(|source| source.parent().is_some())
        .ok_or("无法识别 Codex 程序目录。")?;
    let name = executable.file_name().ok_or("无法识别 Codex 程序。")?;
    check_installation(&executable)?;

    let canonical_destination =
        fs::canonicalize(destination).map_err(|_| "无法访问目标文件夹。")?;
    if canonical_destination.starts_with(source) {
        return Err("请选择原 Codex 程序目录以外的位置。".into());
    }
    let ignored_home = fs::canonicalize(codex_home)
        .ok()
        .filter(|home| home.starts_with(source));
    if ignored_home.as_deref() == Some(source) {
        return Err("Codex 程序与数据使用同一目录，无法单独复制程序。".into());
    }

    let target = destination.join("Codex");
    require_available(&target)?;
    let staging = tempfile::Builder::new()
        .prefix(".aihub-codex-copy-")
        .tempdir_in(destination)
        .map_err(|err| match err.kind() {
            io::ErrorKind::StorageFull => "目标磁盘空间不足。",
            _ => "无法在目标文件夹中创建副本，请选择当前账户可写的位置。",
        })?;

    copy_contents(source, staging.path(), ignored_home.as_deref())?;
    let staged_executable = staging.path().join(name);
    check_installation(&staged_executable)?;
    validate(&staged_executable)?;

    require_available(&target)?;
    // The Windows directory rename fails if the destination is already occupied.
    fs::rename(staging.path(), &target).map_err(|err| {
        if fs::symlink_metadata(&target).is_ok() {
            TARGET_EXISTS
        } else {
            copy_error(err)
        }
    })?;
    let _ = staging.keep();
    Ok(target.join(name))
}

fn check_installation(executable: &Path) -> Result<(), String> {
    let resources = executable
        .parent()
        .ok_or("无法识别 Codex 程序目录。")?
        .join("resources");
    if !executable.is_file()
        || !resources.join("app.asar").is_file()
        || !resources.join("codex.exe").is_file()
    {
        return Err("Codex 程序目录不完整，缺少主程序、桌面资源或插件管理组件。".into());
    }
    Ok(())
}

fn require_available(target: &Path) -> Result<(), String> {
    match fs::symlink_metadata(target) {
        Ok(_) => Err(TARGET_EXISTS.into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("无法检查目标文件夹。".into()),
    }
}

fn copy_contents(source: &Path, target: &Path, ignored_home: Option<&Path>) -> Result<(), String> {
    for entry in fs::read_dir(source).map_err(copy_error)? {
        let entry = entry.map_err(copy_error)?;
        let path = entry.path();
        if ignored_home == Some(path.as_path()) {
            continue;
        }
        let metadata = entry.metadata().map_err(copy_error)?;
        let file_type = metadata.file_type();
        if is_link(&metadata) || !(file_type.is_file() || file_type.is_dir()) {
            return Err("Codex 程序目录包含链接或特殊文件，无法复制完整程序。".into());
        }
        let to = target.join(entry.file_name());
        if file_type.is_dir() {
            fs::create_dir(&to).map_err(copy_error)?;
            copy_contents(&path, &to, ignored_home)?;
        } else {
            // New files inherit the destination permissions and keep the source bytes.
            let mut input = File::open(&path).map_err(copy_error)?;
            let mut output = File::create_new(&to).map_err(copy_error)?;
            let bytes = io::copy(&mut input, &mut output).map_err(copy_error)?;
            if bytes != metadata.len() || input.metadata().map_err(copy_error)?.len() != bytes {
                return Err("复制期间 Codex 程序文件发生变化，请在更新完成后重试。".into());
            }
        }
    }
    Ok(())
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        // A compressed WindowsApps file can have a reparse tag without being a link.
        if metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    metadata.file_type().is_symlink()
}

fn copy_error(error: io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::PermissionDenied => {
            "Windows 拒绝访问，请确认 Codex 安装文件可读、目标文件夹可写。"
        }
        io::ErrorKind::StorageFull => "目标磁盘空间不足。",
        _ => "无法复制 Codex 程序，请检查安装和目标磁盘后重试。",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(root: &Path) -> PathBuf {
        let resources = root.join("resources");
        fs::create_dir_all(resources.join("cua_node/bin")).unwrap();
        fs::write(resources.join("app.asar"), b"renderer").unwrap();
        fs::write(resources.join("codex.exe"), b"plugin cli").unwrap();
        fs::write(resources.join("cua_node/bin/node.exe"), b"runtime").unwrap();
        let exe = root.join("ChatGPT.exe");
        fs::write(&exe, b"desktop").unwrap();
        exe
    }

    #[test]
    fn copies_the_program_and_keeps_the_source_and_data() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("original");
        let exe = install(&source);
        let original_cli = source.join("resources/codex.exe");
        let original_permissions = fs::metadata(&original_cli).unwrap().permissions();
        let mut readonly = original_permissions.clone();
        readonly.set_readonly(true);
        fs::set_permissions(&original_cli, readonly).unwrap();
        let home = source.join(".codex");
        fs::create_dir(&home).unwrap();
        fs::write(home.join("config.toml"), "local profile").unwrap();
        let parent = root.path().join("D 盘程序");
        fs::create_dir(&parent).unwrap();
        let copied = copy_installation(&exe, &parent, &home, |staged| {
            assert_eq!(fs::read(staged).unwrap(), b"desktop");
            assert!(!parent.join("Codex").exists());
            Ok(())
        })
        .unwrap();
        assert_eq!(copied, parent.join("Codex/ChatGPT.exe"));
        assert_eq!(
            fs::read(parent.join("Codex/resources/cua_node/bin/node.exe")).unwrap(),
            b"runtime"
        );
        assert!(!fs::metadata(parent.join("Codex/resources/codex.exe"))
            .unwrap()
            .permissions()
            .readonly());
        assert!(fs::metadata(&original_cli)
            .unwrap()
            .permissions()
            .readonly());
        fs::set_permissions(original_cli, original_permissions).unwrap();
        assert!(exe.is_file());
        assert!(home.join("config.toml").is_file());
        assert!(!parent.join("Codex/.codex").exists());
        assert_eq!(fs::read_dir(parent).unwrap().count(), 1);
    }

    #[test]
    fn retains_the_original_when_verification_fails() {
        let root = tempfile::tempdir().unwrap();
        let exe = install(&root.path().join("original"));
        let parent = root.path().join("destination");
        fs::create_dir(&parent).unwrap();
        let result = copy_installation(&exe, &parent, &root.path().join(".codex"), |_| {
            Err("invalid signature".into())
        });
        assert_eq!(result.unwrap_err(), "invalid signature");
        assert!(exe.is_file());
        assert_eq!(fs::read_dir(parent).unwrap().count(), 0);
    }

    #[test]
    fn rejects_an_existing_target_or_a_destination_inside_the_source() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("original");
        let exe = install(&source);
        let home = root.path().join(".codex");
        fs::create_dir(root.path().join("Codex")).unwrap();
        fs::write(root.path().join("Codex/keep.txt"), "existing").unwrap();
        let unexpected = |_: &Path| panic!("invalid target must not be validated");
        let conflict = copy_installation(&exe, root.path(), &home, unexpected).unwrap_err();
        assert_eq!(conflict, TARGET_EXISTS);
        assert_eq!(
            fs::read_to_string(root.path().join("Codex/keep.txt")).unwrap(),
            "existing"
        );
        let nested = source.join("resources");
        assert!(copy_installation(&exe, &nested, &home, unexpected).is_err());
        assert!(!nested.join("Codex").exists());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_to_follow_links_outside_the_program() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("original");
        let exe = install(&source);
        std::os::unix::fs::symlink(root.path(), source.join("outside")).unwrap();
        assert!(
            copy_installation(&exe, root.path(), &root.path().join(".codex"), |_| {
                panic!("link must stop the copy")
            })
            .is_err()
        );
        assert!(!root.path().join("Codex").exists());
    }
}
