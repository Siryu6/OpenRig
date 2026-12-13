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

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use tracing::{info, warn};

/// Name of a copy's folder in [`FILES_DIR`]: the content hash, 16 hex
/// digits (`lv2_state::keep_made_file`)
fn is_copy_folder(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Name of a copy still being written (left by a run cut short)
fn is_partial(name: &str) -> bool {
    name.starts_with(".partial")
}

/// The copy folders named in `text`: what follows `lv2-state/files/`,
/// whatever comes before it (`file:///openrig-data/`, an absolute path)
fn named_in(text: &str, out: &mut BTreeSet<String>) {
    let marker = format!("{STATE_DIR}/{FILES_DIR}/");
    for (at, _) in text.match_indices(&marker) {
        let rest = text.get(at + marker.len()..).unwrap_or_default();
        let name: String = rest
            .chars()
            .take_while(char::is_ascii_hexdigit)
            .take(17)
            .collect();
        if is_copy_folder(&name) {
            out.insert(name.to_ascii_lowercase());
        }
    }
}

/// Every string of a JSON document (states are Turtle held in strings)
fn json_strings(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::String(s) => named_in(s, out),
        serde_json::Value::Array(items) => items.iter().for_each(|v| json_strings(v, out)),
        serde_json::Value::Object(map) => map.values().for_each(|v| json_strings(v, out)),
        _ => {}
    }
}

/// The copy folders the saved data of `data_dir` names: presets, block
/// settings, the session, setlists, rigs, every file a backup keeps with
/// them. None when one of them cannot be read: better keep everything.
fn referenced(data_dir: &Path) -> Option<BTreeSet<String>> {
    use crate::backup::Part;
    let parts = [Part::Settings, Part::Presets, Part::Setlists, Part::Rigs];
    let mut names = BTreeSet::new();
    for (rel, _) in crate::backup::files(data_dir, &parts) {
        if rel.starts_with(&format!("{STATE_DIR}/")) {
            continue;
        }
        let bytes = match fs::read(data_dir.join(&rel)) {
            Ok(bytes) => bytes,
            Err(e) => {
                warn!(file = %rel, error = %e, "Cannot read a saved file; plugin state files kept");
                return None;
            }
        };
        match serde_json::from_slice::<serde_json::Value>(&bytes) {
            Ok(json) => json_strings(&json, &mut names),
            // Not JSON: what its text names
            Err(_) => named_in(&String::from_utf8_lossy(&bytes), &mut names),
        }
    }
    Some(names)
}

/// Bytes of the files under `dir`
fn size_of(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

/// Remove the copies of plugin-made files that no saved preset, block
/// setting, session, setlist or rig names any more, and copies left half
/// written. Only at start, before the session loads: no instance exists,
/// so no state is being saved and none is held unsaved (states live in
/// memory only once something is loaded).
pub fn remove_unused(data_dir: &Path) {
    let files = data_dir.join(STATE_DIR).join(FILES_DIR);
    let Ok(entries) = fs::read_dir(&files) else {
        return;
    };
    let folders: Vec<String> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| is_copy_folder(name))
        .collect();
    if folders.is_empty() {
        return;
    }
    let Some(used) = referenced(data_dir) else {
        return;
    };
    let (mut removed, mut bytes) = (0usize, 0u64);
    for name in folders {
        let folder = files.join(&name);
        if !used.contains(&name.to_ascii_lowercase()) {
            let size = size_of(&folder);
            match fs::remove_dir_all(&folder) {
                Ok(()) => {
                    info!(folder = %name, bytes = size, "Removed a plugin state file no saved state names");
                    removed += 1;
                    bytes += size;
                }
                Err(e) => {
                    warn!(path = %folder.display(), error = %e, "Cannot remove an unused plugin state file")
                }
            }
            continue;
        }
        let Ok(inside) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in inside.flatten() {
            if entry.file_name().to_str().is_some_and(is_partial) {
                if let Err(e) = fs::remove_file(entry.path()) {
                    warn!(path = %entry.path().display(), error = %e, "Cannot remove a half-written plugin state file");
                }
            }
        }
    }
    if removed > 0 {
        info!(
            folders = removed,
            bytes, "Unused plugin state files removed"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, path: &str, contents: &str) {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn state(hash: &str) -> String {
        format!("<urn:openrig:state> <urn:x#file> <file:///openrig-data/lv2-state/files/{hash}/take%201.wav> .")
    }

    #[test]
    fn names_are_found_in_states_and_paths() {
        let mut found = BTreeSet::new();
        named_in(&state("0123456789abcdef"), &mut found);
        named_in(
            "/data/pedalboard/lv2-state/files/FEDCBA9876543210/x",
            &mut found,
        );
        // Not a copy folder: too short, too long, not hex
        named_in(
            "lv2-state/files/0123/x lv2-state/files/0123456789abcdef0/x",
            &mut found,
        );
        named_in("lv2-state/files/0123456789abcdeg/x", &mut found);
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            ["0123456789abcdef", "fedcba9876543210"]
        );
    }

    #[test]
    fn only_copies_no_saved_state_names_go() {
        let dir = std::env::temp_dir().join(format!("openrig-state-gc-{}", uuid::Uuid::new_v4()));
        let json = |s: String| {
            serde_json::to_string(&serde_json::json!({ "chain": { "states": { "3": s } } }))
                .unwrap()
        };
        // Named by a preset, block settings, the session, a setlist, a rig
        let kept = [
            ("presets/a.json", "1000000000000001"),
            ("block-presets/x.json", "1000000000000002"),
            ("session.json", "1000000000000003"),
            ("scenes/gig.json", "1000000000000004"),
            ("rigs/r.openrig", "1000000000000005"),
        ];
        for (file, hash) in kept {
            put(&dir, file, &json(state(hash)));
            put(&dir, &format!("lv2-state/files/{hash}/take 1.wav"), "kept");
        }
        // Not JSON: its text still counts
        put(
            &dir,
            "presets/odd.json",
            &format!("{{ broken {}", state("1000000000000006")),
        );
        put(&dir, "lv2-state/files/1000000000000006/take 1.wav", "kept");
        // Unused, a half-written copy, and a folder the app did not make
        put(&dir, "lv2-state/files/2000000000000001/old.wav", "old");
        put(&dir, "lv2-state/files/2000000000000002/.partial.tmp", "cut");
        put(&dir, "lv2-state/files/1000000000000001/.partial.tmp", "cut");
        put(&dir, "lv2-state/files/mine/keep.wav", "mine");
        // A state only an older backup holds is not this data's
        put(
            &dir,
            ".restore/undo/presets/u.json",
            &json(state("2000000000000001")),
        );

        remove_unused(&dir);
        let files = dir.join("lv2-state/files");
        for hash in [
            "1000000000000001",
            "1000000000000002",
            "1000000000000003",
            "1000000000000004",
            "1000000000000005",
            "1000000000000006",
        ] {
            assert!(files.join(hash).join("take 1.wav").is_file(), "{hash}");
        }
        assert!(!files.join("2000000000000001").exists());
        assert!(!files.join("2000000000000002").exists());
        assert!(!files.join("1000000000000001/.partial.tmp").exists());
        assert!(files.join("mine/keep.wav").is_file());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn nothing_goes_when_a_saved_file_cannot_be_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("openrig-state-gc-{}", uuid::Uuid::new_v4()));
        put(&dir, "presets/a.json", "{}");
        put(&dir, "lv2-state/files/2000000000000001/old.wav", "old");
        let preset = dir.join("presets/a.json");
        fs::set_permissions(&preset, fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads it anyway: nothing to check then
        if fs::read(&preset).is_err() {
            remove_unused(&dir);
            assert!(dir
                .join("lv2-state/files/2000000000000001/old.wav")
                .is_file());
        }
        fs::set_permissions(&preset, fs::Permissions::from_mode(0o644)).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
