use std::{
    io,
    path::{Component, Path, PathBuf},
};

pub fn path_key(path: &Path) -> String {
    let name = path.to_string_lossy();
    if cfg!(windows) {
        let name = name.replace('/', "\\");
        if let Some(unc) = name.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}").to_lowercase();
        }
        return name.trim_start_matches(r"\\?\").to_lowercase();
    }
    name.into_owned()
}

/// Compare directory entries even before a file exists. Restored paths can
/// use short names or directory aliases that the save picker has resolved.
/// Keep distinct hard links separate and only probe parents for matching names.
pub fn same_entry(a: &Path, b: &Path) -> bool {
    fn parts(path: &Path) -> Option<(&Path, &std::ffi::OsStr)> {
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Some((parent, path.file_name()?))
    }

    let (Some((dir_a, name_a)), Some((dir_b, name_b))) = (parts(a), parts(b)) else {
        return false;
    };
    // Whole-string lowercasing changes a word-final Σ to ς, although the
    // Windows names ΟΣ and οσ can refer to the same entry.
    let same_name = name_a == name_b
        || (cfg!(windows)
            && name_a
                .to_string_lossy()
                .chars()
                .flat_map(char::to_lowercase)
                .eq(name_b
                    .to_string_lossy()
                    .chars()
                    .flat_map(char::to_lowercase)));
    same_name
        && (dir_a == dir_b
            || (cfg!(windows) && path_key(dir_a) == path_key(dir_b))
            || super::same_file(dir_a, dir_b))
}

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
pub fn validate_path_for_write(path: &str) -> io::Result<PathBuf> {
    let input = checked_input(path).map_err(io::Error::other)?;
    let resolved = if input.try_exists()? {
        input.canonicalize()?
    } else {
        let parent = input.parent().filter(|p| !p.as_os_str().is_empty());
        let file_name = input
            .file_name()
            .ok_or_else(|| io::Error::other("Invalid file name."))?;
        let parent_canonical = match parent {
            Some(p) => p.canonicalize()?,
            None => std::env::current_dir()?,
        };
        parent_canonical.join(file_name)
    };

    if std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .ok()
        .is_some_and(|exe| super::same_file(&exe, &resolved))
    {
        return Err(io::Error::other("Access to this path is not allowed."));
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

fn replace_cr(content: &str) -> Option<String> {
    content
        .contains('\r')
        .then(|| content.replace("\r\n", "\n").replace('\r', "\n"))
}

/// Text entering an editor from a conversion, extraction or preview.
pub fn normalize_lines(content: String) -> String {
    replace_cr(&content).unwrap_or(content)
}

pub fn normalize_line_endings(content: &str, line_ending: Option<&str>) -> String {
    let text = replace_cr(content).unwrap_or_else(|| content.to_owned());
    match line_ending {
        Some("CRLF") => text.replace('\n', "\r\n"),
        Some("CR") => text.replace('\n', "\r"),
        _ => text,
    }
}

#[cfg(test)]
#[path = "path_tests.rs"]
mod tests;
