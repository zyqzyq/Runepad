//! Stage writes beside their destination so replacement never truncates the live file.

use std::{
    fs::Metadata,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};
use tempfile::{NamedTempFile, TempPath};
use tokio::{fs, io::AsyncWriteExt};

pub struct StagedFile {
    path: PathBuf,
    temp: TempPath,
    previous: Option<Metadata>,
}

// Keep the OS error kind so a denied create or replace can offer UAC.
fn with_context(context: &'static str, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{context}: {error}"))
}

impl StagedFile {
    pub async fn prepare(path: &Path, bytes: &[u8]) -> io::Result<Self> {
        let previous = match fs::symlink_metadata(path).await {
            Ok(meta) if meta.is_file() && !meta.permissions().readonly() => Some(meta),
            Ok(_) => {
                return Err(io::Error::other(
                    "Destination is read-only or not a regular file.",
                ))
            }
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => return Err(with_context("Cannot inspect destination", e)),
        };
        let parent = path
            .parent()
            .ok_or_else(|| io::Error::other("Invalid destination."))?
            .to_owned();
        let (file, temp) = tokio::task::spawn_blocking(move || NamedTempFile::new_in(parent))
            .await
            .map_err(io::Error::other)?
            .map_err(|e| with_context("Cannot create temporary file", e))?
            .into_parts();
        let mut file = fs::File::from_std(file);
        file.write_all(bytes)
            .await
            .map_err(|e| with_context("Cannot write temporary file", e))?;
        file.flush()
            .await
            .map_err(|e| with_context("Cannot flush temporary file", e))?;
        #[cfg(unix)]
        if let Some(meta) = &previous {
            use std::os::unix::fs::PermissionsExt;
            let permissions = std::fs::Permissions::from_mode(meta.permissions().mode() & 0o777);
            file.set_permissions(permissions).await?;
        }
        file.sync_all()
            .await
            .map_err(|e| with_context("Cannot sync temporary file", e))?;
        Ok(Self {
            path: path.to_owned(),
            temp,
            previous,
        })
    }

    /// Run on a blocking worker. For a newly created path, never replace a file
    /// that appeared while the temporary file was being written.
    pub fn commit(self) -> io::Result<()> {
        if self.previous.is_some() {
            self.temp.persist(&self.path)
        } else {
            self.temp.persist_noclobber(&self.path)
        }
        .map_err(|e| with_context("Cannot replace destination", e.error))
    }
}
