// Runepad | Module: system_ops | Depends on: std::env, utils::path

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const OPEN_FILES_EVENT: &str = "runepad://open-files";
const OPEN_WITH_RUNEPAD_FLAG: &str = "--open-with-runepad";

fn current_exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()?.canonicalize().ok()
}

fn resolve_launch_path(arg: OsString, cwd: Option<&Path>, exe: Option<&Path>) -> Option<String> {
    if arg == OPEN_WITH_RUNEPAD_FLAG {
        return None;
    }

    let path = PathBuf::from(arg);
    let candidate = if path.is_absolute() {
        path
    } else if let Some(cwd) = cwd {
        cwd.join(path)
    } else {
        path
    };
    let canonical = candidate.canonicalize().ok()?;
    if !canonical.is_file() {
        return None;
    }
    if Some(canonical.as_path()) == exe {
        return None;
    }

    Some(canonical.to_string_lossy().to_string())
}

pub fn launch_files_from_args<I>(args: I, cwd: Option<&Path>) -> Vec<String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut args = args.into_iter().peekable();
    if args.peek().is_none() {
        return Vec::new();
    }
    let exe = current_exe_path();
    args.filter_map(|arg| resolve_launch_path(arg, cwd, exe.as_deref()))
        .collect()
}

#[tauri::command]
pub async fn get_launch_files() -> Result<Vec<String>, String> {
    tokio::task::spawn_blocking(|| launch_files_from_args(std::env::args_os().skip(1), None))
        .await
        .map_err(|e| format!("Cannot resolve launch files: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn launch_arguments_keep_order_and_resolve_against_the_callers_directory() {
        let dir = tempfile::tempdir().expect("dir");
        let first = dir.path().join("文档.txt");
        let second = dir.path().join("second.txt");
        std::fs::write(&first, "1").expect("fixture");
        std::fs::write(&second, "2").expect("fixture");
        let args = [
            std::env::current_exe()
                .expect("executable")
                .into_os_string(),
            OPEN_WITH_RUNEPAD_FLAG.into(),
            "文档.txt".into(),
            "missing.txt".into(),
            dir.path().as_os_str().to_owned(),
            second.as_os_str().to_owned(),
        ];
        assert_eq!(
            launch_files_from_args(args, Some(dir.path())),
            [first, second].map(|p| {
                p.canonicalize()
                    .expect("canonical")
                    .to_string_lossy()
                    .into_owned()
            })
        );
    }
}
