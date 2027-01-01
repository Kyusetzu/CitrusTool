//! The `citrustool` commands as a library: the CLI binary dispatches to them, and the GUI uses
//! [`ops`] to run them and show their reports.

pub mod archive_cmd;
pub mod audio_cmd;
pub mod build_cmd;
pub mod decompress_cmd;
pub mod deliver;
pub mod export_elf_cmd;
pub mod extract_cmd;
pub mod files_cmd;
pub mod front;
pub mod hex_cmd;
pub mod info_cmd;
pub mod keys_cmd;
pub mod layeredfs_cmd;
pub mod layout_cmd;
pub mod model_cmd;
pub mod new_cmd;
pub mod notes;
pub mod open_cmd;
pub mod ops;
pub mod plain_cmd;
pub mod send_cmd;
pub mod signals;
pub mod text_cmd;
pub mod texture_cmd;
pub mod verify_cmd;
pub mod video_cmd;

/// Standard output closed early (EPIPE, as `citrustool files | head` does): the command stops
/// there and the CLI exits quietly with status 0.
#[derive(Debug, thiserror::Error)]
#[error("standard output was closed")]
pub struct StdoutClosed;

/// Standard output for the CLI's reports: every command writes through it, so a closed pipe
/// ends the command as [`StdoutClosed`] instead of a "Broken pipe" error or a panic.
pub struct Stdout(std::io::Stdout);

/// The CLI's [`Stdout`].
pub fn stdout() -> Stdout {
    Stdout(std::io::stdout())
}

fn closed(err: std::io::Error) -> std::io::Error {
    if err.kind() == std::io::ErrorKind::BrokenPipe {
        std::io::Error::other(StdoutClosed)
    } else {
        err
    }
}

impl std::io::Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.write(buf).map_err(closed)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.0.flush().map_err(closed)
    }
}

/// The message of `err` and of what caused it, where the message does not say that already (the
/// errors of the crates below include their causes).
pub fn with_causes(err: &anyhow::Error) -> String {
    let mut out = err.to_string();
    for cause in err.chain().skip(1) {
        let cause = cause.to_string();
        if !out.contains(&cause) {
            out = format!("{out}: {cause}");
        }
    }
    out
}

/// What to do about `err` where its own words do not say: for now only missing keys.
pub fn hint(err: &anyhow::Error) -> Option<&'static str> {
    use citrus_core::error::ReadError;
    let keys = |cause: &(dyn std::error::Error + 'static)| {
        matches!(
            cause.downcast_ref::<ReadError>(),
            Some(ReadError::MissingKeys { .. })
        ) || cause.to_string().contains("missing keys: ")
    };
    err.chain().any(keys).then_some(
        "the title is encrypted. `citrustool keys import <file>` takes the keys of an emulator, \
         `citrustool keys derive <folder>` those of a console dump; step by step: \
         https://github.com/Kyusetzu/CitrusTool/blob/main/docs/keys.md",
    )
}

/// Whether `err` is [`StdoutClosed`], on its own or inside an I/O error.
pub fn is_stdout_closed(err: &anyhow::Error) -> bool {
    err.chain().any(|cause| {
        cause.is::<StdoutClosed>()
            || cause
                .downcast_ref::<std::io::Error>()
                .and_then(|e| e.get_ref())
                .is_some_and(|inner| inner.is::<StdoutClosed>())
    })
}

/// Whether `err` is a cancellation: by Ctrl+C or SIGTERM, or a job's Cancel.
pub fn is_cancelled(err: &anyhow::Error) -> bool {
    use citrus_core::error::ReadError;
    use citrus_core::extract::ExtractError;
    if let Some(err) = err.downcast_ref::<citrus_core::build::BuildError>() {
        return matches!(err, citrus_core::build::BuildError::Cancelled);
    }
    if let Some(err) = err.downcast_ref::<citrustool_archive::ArchiveError>() {
        return matches!(err, citrustool_archive::ArchiveError::Cancelled);
    }
    use citrustool_audio::AudioError;
    use citrustool_video::VideoError;
    if let Some(err) = err.downcast_ref::<AudioError>() {
        return matches!(err, AudioError::Cancelled);
    }
    if let Some(err) = err.downcast_ref::<VideoError>() {
        return matches!(
            err,
            VideoError::Cancelled | VideoError::Sound(AudioError::Cancelled)
        );
    }
    if let Some(err) = err.downcast_ref::<citrustool_texture::TextureError>() {
        return matches!(err, citrustool_texture::TextureError::Cancelled);
    }
    if let Some(err) = err.downcast_ref::<citrustool_model::ModelError>() {
        return matches!(err, citrustool_model::ModelError::Cancelled);
    }
    match err.downcast_ref::<ExtractError>() {
        Some(ExtractError::Cancelled) => return true,
        Some(_) => return false,
        None => {}
    }
    matches!(
        err.downcast_ref::<ReadError>(),
        Some(ReadError::Io { source, .. }) if source.kind() == std::io::ErrorKind::Interrupted
    )
}
