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

/// Whether `err` is a cancellation by Ctrl+C or SIGTERM.
pub fn is_cancelled(err: &anyhow::Error) -> bool {
    use citrus_core::error::ReadError;
    use citrus_core::extract::ExtractError;
    if let Some(err) = err.downcast_ref::<citrus_core::build::BuildError>() {
        return matches!(err, citrus_core::build::BuildError::Cancelled);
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
