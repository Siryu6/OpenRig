//! Where LV2 plugin states keep their files in the data directory
//! (`lv2-state/`). Not behind the `lv2` feature: backups hold this folder
//! whatever the build.

/// Folder of the data directory with the files of saved states
pub const STATE_DIR: &str = "lv2-state";
/// Folder of [`STATE_DIR`] holding a copy of each file a plugin made and
/// a saved state names (`files/<hash>/<name>`)
pub const FILES_DIR: &str = "files";
/// Folder of [`STATE_DIR`] where running instances make their files:
/// scratch, removed at start and never in a backup
pub const SCRATCH_DIR: &str = "scratch";
