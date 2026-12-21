use std::path::{Component, Path, PathBuf};

fn checked_input(path: &str) -> Result<&Path, String> {
    let path = Path::new(path);
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err("Path traversal is not allowed.".into());
        }
        #[cfg(windows)]
        if let Component::Normal(name) = component {
            let name = name.to_string_lossy();
            if name.contains(':') || name.ends_with(['.', ' ']) {
                return Err("Invalid Windows file name or alternate stream.".into());
            }
        }
    }
    Ok(path)
}

/// Validate path for reading an existing file.
pub fn validate_user_path(path: &str) -> Result<PathBuf, String> {
    checked_input(path)?
        .canonicalize()
        .map_err(|e| format!("Invalid path: {e}"))
}

/// Validate path for writing (file may not exist yet).
pub fn validate_path_for_write(path: &str) -> Result<PathBuf, String> {
    let input = checked_input(path)?;
    let resolved = if input.try_exists().map_err(|e| e.to_string())? {
        input
            .canonicalize()
            .map_err(|e| format!("Invalid path: {e}"))?
    } else {
        let parent = input.parent().filter(|p| !p.as_os_str().is_empty());
        let file_name = input
            .file_name()
            .ok_or_else(|| "Invalid file name.".to_string())?;
        let parent_canonical = match parent {
            Some(p) => p
                .canonicalize()
                .map_err(|e| format!("Parent directory is invalid: {e}"))?,
            None => std::env::current_dir().map_err(|e| format!("Cannot resolve path: {e}"))?,
        };
        parent_canonical.join(file_name)
    };

    if std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .is_some_and(|exe| super::same_file(&exe, &resolved))
    {
        return Err("Access to this path is not allowed.".to_string());
    }

    Ok(resolved)
}

pub fn detect_line_ending(content: &str) -> String {
    if !content.contains('\r') {
        return "LF".into();
    }
    let mut eol = None;
    let mut bytes = content.bytes().peekable();
    while let Some(b) = bytes.next() {
        let current = match b {
            b'\r' if bytes.next_if_eq(&b'\n').is_some() => "CRLF",
            b'\r' => "CR",
            b'\n' => "LF",
            _ => continue,
        };
        if eol.replace(current).is_some_and(|old| old != current) {
            return "Mixed".into();
        }
    }
    eol.unwrap_or("LF").into()
}

pub fn normalize_line_endings(content: &str, line_ending: Option<&str>) -> String {
    let text = if content.contains('\r') {
        content.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        content.to_owned()
    };
    match line_ending {
        Some("CRLF") => text.replace('\n', "\r\n"),
        Some("CR") => text.replace('\n', "\r"),
        _ => text,
    }
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
