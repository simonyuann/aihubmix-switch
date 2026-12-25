//! Run the actual terminal module's regressions without rebuilding the desktop UI.
#![allow(dead_code)]

#[path = "../../../src-tauri/src/session_manager/terminal/mod.rs"]
mod terminal;

#[test]
fn rejected_resume_never_needs_the_desktop_environment() {
    let launcher = terminal::launch::TerminalLauncher {
        is_valid_shell: |_| panic!("unexpected shell lookup"),
        shell_home: || panic!("unexpected shell home lookup"),
        #[cfg(target_os = "macos")]
        terminal_home: || panic!("unexpected terminal home lookup"),
        #[cfg(target_os = "windows")]
        effective_path: || panic!("unexpected PATH lookup"),
        #[cfg(target_os = "windows")]
        creation_flags: 0,
    };
    assert_eq!(
        launcher.launch_terminal("unsupported", "  ", None, None),
        Err("Resume command is empty".to_string())
    );
    assert_eq!(
        launcher.launch_terminal("unsupported", "resume", None, None),
        Err("Unsupported terminal target: unsupported".to_string())
    );
}
