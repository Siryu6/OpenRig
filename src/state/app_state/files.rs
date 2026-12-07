//! Models, IR and other files the blocks load

use super::*;

impl AppState {
    /// Where the files loaded by blocks (NAM models, impulse responses) are
    /// looked for
    pub fn models_dir(&self) -> PathBuf {
        self.data_dir.join("models")
    }

    /// Saved loops of the looper
    pub fn loops_dir(&self) -> PathBuf {
        crate::audio::loop_files::dir(&self.data_dir)
    }

    /// Files the block `uri` can load from the models directory
    /// (subdirectories included), as paths relative to it, sorted
    pub fn list_files(&self, uri: &str) -> Vec<String> {
        self.list_files_where(|path| crate::plugins::scanner::accepts_file(uri, path))
    }

    /// Files of the models directory (subdirectories included) that
    /// `accepts` takes, as paths relative to it, sorted
    fn list_files_where(&self, accepts: impl Fn(&Path) -> bool) -> Vec<String> {
        /// Deeper folders are left out (a symbolic link to a parent folder
        /// would otherwise recurse until the stack overflows)
        const MAX_DEPTH: usize = 16;
        fn walk(
            dir: &Path,
            root: &Path,
            depth: usize,
            accepts: &dyn Fn(&Path) -> bool,
            out: &mut Vec<String>,
        ) {
            let Ok(entries) = std::fs::read_dir(dir) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    if depth < MAX_DEPTH {
                        walk(&path, root, depth + 1, accepts, out);
                    }
                } else if accepts(&path) {
                    if let Ok(relative) = path.strip_prefix(root) {
                        out.push(portable(relative));
                    }
                }
            }
        }
        let root = self.models_dir();
        let mut models = Vec::new();
        walk(&root, &root, 0, &accepts, &mut models);
        models.sort_by_key(|m| m.to_lowercase());
        models
    }

    /// Models the block `uri` can load, grouped by tone (folder): the tones
    /// of the block's own gears first, then the others of the same kind
    /// (an outboard spring tank IR in a Space block), each sorted by title
    pub fn list_packs(&self, uri: &str) -> Vec<ModelPack> {
        let gears = crate::plugins::scanner::file_block(uri).map_or(&[][..], |b| b.gears);
        let mut packs = self.packs_of(self.list_files(uri));
        // Stable: the titles stay sorted within each group
        packs.sort_by_key(|p| p.gear.as_deref().is_some_and(|g| !gears.contains(&g)));
        packs
    }

    /// `files` grouped by tone (folder), sorted by title
    fn packs_of(&self, files: Vec<String>) -> Vec<ModelPack> {
        let mut by_dir: Vec<(PathBuf, Vec<String>)> = Vec::new();
        for file in files {
            let dir = Path::new(&file)
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default();
            match by_dir
                .iter_mut()
                .find(|(d, _)| *d == dir && !dir.as_os_str().is_empty())
            {
                Some((_, files)) => files.push(file),
                None => by_dir.push((dir, vec![file])),
            }
        }
        let root = self.models_dir();
        let mut packs: Vec<ModelPack> = by_dir
            .into_iter()
            .map(|(dir, files)| ModelPack::new(&root, &dir, files))
            .collect();
        packs.sort_by_key(|p| p.title.to_lowercase());
        packs
    }

    /// The tone `file` belongs to, with its other presets
    pub fn model_pack(&self, uri: &str, file: &str) -> Option<ModelPack> {
        let dir = Path::new(file)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let files = if dir.as_os_str().is_empty() {
            vec![file.to_string()]
        } else {
            let root = self.models_dir();
            // A file added or removed, or tone.json rewritten, changes one
            // of these times
            let modified = crate::sync::modified;
            let changed =
                modified(&root.join(&dir)).max(modified(&root.join(&dir).join("tone.json")));
            return self
                .packs
                .get_or((uri.to_string(), dir.clone()), changed, || {
                    let mut files: Vec<String> = std::fs::read_dir(root.join(&dir))
                        .ok()?
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_file() && crate::plugins::scanner::accepts_file(uri, p))
                        .filter_map(|p| Some(portable(&dir.join(p.file_name()?))))
                        .collect();
                    files.sort_by_key(|f| f.to_lowercase());
                    Some(ModelPack::new(&root, &dir, files))
                });
        };
        Some(ModelPack::new(&self.models_dir(), &dir, files))
    }

    /// Choose the model of a block (None to unload it); rebuilds the chain
    /// since loading a model is not real-time safe
    pub fn set_plugin_file(&self, instance_id: usize, file: Option<String>) -> Result<()> {
        self.edit(|c| {
            match c.find(instance_id) {
                Some(ChainNode::Plugin { .. }) => {}
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            }
            match file {
                Some(file) => c.files.insert(instance_id, file),
                None => c.files.remove(&instance_id),
            };
            Ok(())
        })
    }

    /// Files chosen for the LV2 file parameters of a block, by parameter URI
    pub fn param_files(&self, instance_id: usize) -> BTreeMap<String, String> {
        self.effect_chain
            .locked()
            .param_files
            .get(&instance_id)
            .cloned()
            .unwrap_or_default()
    }

    /// Choose the file of an LV2 file parameter (None to clear it, which
    /// only takes effect on a new instance); rebuilds the chain, whose new
    /// instance loads it before it plays
    pub fn set_param_file(
        &self,
        instance_id: usize,
        param: &str,
        file: Option<String>,
    ) -> Result<()> {
        self.edit(|c| {
            match c.find(instance_id) {
                Some(ChainNode::Plugin { .. }) => {}
                _ => return Err(anyhow!("Plugin {} not found", instance_id)),
            }
            let files = c.param_files.entry(instance_id).or_default();
            match file {
                Some(file) => files.insert(param.to_string(), file),
                None => files.remove(param),
            };
            if files.is_empty() {
                c.param_files.remove(&instance_id);
            }
            Ok(())
        })
    }

    /// Files a block's LV2 file parameter `param` can load from the models
    /// directory, grouped by folder like the models of the built-in blocks
    pub fn list_param_packs(&self, uri: &str, param: &str) -> Vec<ModelPack> {
        let Some(file_param) = self
            .lv2_host
            .scanner()
            .find_by_uri(uri)
            .and_then(|info| info.file_params.iter().find(|p| p.uri == param).cloned())
        else {
            return Vec::new();
        };
        self.packs_of(self.list_files_where(|path| file_param.accepts(path)))
    }

    // === Block settings: saved by the user, or shipped by the plugin ===
}
