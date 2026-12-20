//! Stage writes beside their destination so replacement never truncates the live file.

use std::{
    fs::Metadata,
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};
use tokio::{fs, io::AsyncWriteExt};

pub struct StagedFile {
    path: PathBuf,
    temp: TempPath,
    previous: Option<Metadata>,
}

impl StagedFile {
    pub async fn prepare(path: &Path, bytes: &[u8]) -> Result<Self, String> {
        let previous = match fs::symlink_metadata(path).await {
            Ok(meta) if meta.is_file() && !meta.permissions().readonly() => Some(meta),
            Ok(_) => return Err("Destination is read-only or not a regular file.".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(format!("Cannot inspect destination: {e}")),
        };
        let parent = path.parent().ok_or("Invalid destination.")?.to_owned();
        let (file, temp) = tokio::task::spawn_blocking(move || NamedTempFile::new_in(parent))
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| format!("Cannot create temporary file: {e}"))?
            .into_parts();
        let mut file = fs::File::from_std(file);
        file.write_all(bytes)
            .await
            .map_err(|e| format!("Cannot write temporary file: {e}"))?;
        file.flush()
            .await
            .map_err(|e| format!("Cannot flush temporary file: {e}"))?;
        #[cfg(unix)]
        if let Some(meta) = &previous {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(meta.permissions().mode() & 0o777);
            file.set_permissions(permissions)
                .await
                .map_err(|e| e.to_string())?;
        }
        file.sync_all()
            .await
            .map_err(|e| format!("Cannot sync temporary file: {e}"))?;
        Ok(Self {
            path: path.to_owned(),
            temp,
            previous,
        })
    }

    /// Run on a blocking worker. For a newly created path, never replace a file
    /// that appeared while the temporary file was being written.
    pub fn commit(self) -> Result<(), String> {
        if self.previous.is_some() {
            self.temp.persist(&self.path)
        } else {
            self.temp.persist_noclobber(&self.path)
        }
        .map_err(|e| format!("Cannot replace destination: {}", e.error))
    }
}
