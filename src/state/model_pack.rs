use std::path::{Path, PathBuf};

/// Models of one tone: the files of a folder of the models directory (a
/// TONE3000 download or a folder the user made). A file at the top of the
/// directory is a tone of its own.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelPack {
    pub title: String,
    pub creator: Option<String>,
    /// TONE3000 gear type, if known
    pub gear: Option<String>,
    /// Picture of the tone, saved with its models (TONE3000 downloads)
    pub picture: Option<PathBuf>,
    /// Downloaded from TONE3000: its blocks carry the TONE3000 mark
    pub tone3000: bool,
    /// Presets: paths relative to the models directory, sorted
    pub files: Vec<String>,
}

impl ModelPack {
    pub(super) fn new(root: &Path, dir: &Path, files: Vec<String>) -> Self {
        #[derive(serde::Deserialize)]
        struct ToneInfo {
            title: Option<String>,
            creator: Option<String>,
            gear: Option<String>,
            source: Option<String>,
        }
        let info: Option<ToneInfo> = (!dir.as_os_str().is_empty())
            .then(|| {
                let path = root.join(dir).join(crate::plugins::scanner::TONE_INFO_FILE);
                serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
            })
            .flatten();
        let fallback = if dir.as_os_str().is_empty() {
            files
                .first()
                .map(|f| Self::preset_name(f))
                .unwrap_or_default()
        } else {
            without_id(&dir.file_name().unwrap_or_default().to_string_lossy()).to_string()
        };
        let tone3000 = info
            .as_ref()
            .and_then(|i| i.source.as_deref())
            .is_some_and(|s| s.contains("TONE3000"));
        let (title, creator, gear) = match info {
            Some(info) => (info.title.unwrap_or(fallback), info.creator, info.gear),
            None => (fallback, None, None),
        };
        let picture = (!dir.as_os_str().is_empty())
            .then(|| {
                root.join(dir)
                    .join(crate::plugins::scanner::TONE_PICTURE_FILE)
            })
            .filter(|p| p.is_file());
        Self {
            title,
            creator,
            gear,
            picture,
            tone3000,
            files,
        }
    }

    /// Title for the small rack blocks, without what follows a separator
    /// ("Mesa Boogie 2x12 V30 - XR IR PACK" -> "Mesa Boogie 2x12 V30")
    pub fn short_title(&self) -> String {
        let cut = [" - ", " | ", " (", " [", ": "]
            .iter()
            .filter_map(|sep| self.title.find(sep))
            .filter(|&i| i > 0)
            .min();
        cut.map_or(&*self.title, |i| self.title[..i].trim_end())
            .to_string()
    }

    /// Short preset names: file names without the words every preset of
    /// the tone starts with ("Boss MT-2 - Doom Metal" -> "Doom Metal")
    pub fn preset_labels(&self) -> Vec<String> {
        let names: Vec<String> = self.files.iter().map(|f| Self::preset_name(f)).collect();
        if names.len() < 2 {
            return names;
        }
        let first = &names[0];
        let mut common = names.iter().skip(1).fold(first.len(), |len, name| {
            first
                .char_indices()
                .zip(name.chars())
                .take_while(|((i, a), b)| *i < len && a == b)
                .last()
                .map_or(0, |((i, a), _)| i + a.len_utf8())
        });
        // Cut at a word boundary only (after the whole space: some take
        // more than a byte)
        common = first
            .get(..common)
            .and_then(|f| f.char_indices().rev().find(|(_, c)| c.is_whitespace()))
            .map_or(0, |(i, c)| i + c.len_utf8());
        let trimmed: Vec<String> = names
            .iter()
            .map(|n| {
                n.get(common..)
                    .unwrap_or(n)
                    .trim_start_matches([' ', '-', '_', ':', '·'])
                    .to_string()
            })
            .collect();
        if trimmed.iter().any(String::is_empty) {
            names
        } else {
            trimmed
        }
    }

    /// Display name of a preset: its file name without extension
    pub fn preset_name(file: &str) -> String {
        Path::new(file).file_stem().map_or_else(
            || file.to_string(),
            |s| without_id(&s.to_string_lossy()).to_string(),
        )
    }
}

/// A path relative to the models directory as saved in presets: always
/// with `/`, so presets move between Windows and other systems
pub(super) fn portable(path: &Path) -> String {
    let path = path.to_string_lossy();
    if std::path::MAIN_SEPARATOR == '/' {
        path.into_owned()
    } else {
        path.replace(std::path::MAIN_SEPARATOR, "/")
    }
}

/// TONE3000 folders and models end with their id, which is not shown:
/// "Boss MT-2 [96210]" -> "Boss MT-2"
pub(super) fn without_id(name: &str) -> &str {
    match name.rsplit_once(" [") {
        Some((title, id))
            if id.len() > 1
                && id.ends_with(']')
                && id[..id.len() - 1].bytes().all(|b| b.is_ascii_digit()) =>
        {
            title
        }
        _ => name,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tone3000_ids_are_not_shown() {
        assert_eq!(
            ModelPack::preset_name("Amps/Twin [42]/Clean [7].nam"),
            "Clean"
        );
        assert_eq!(
            ModelPack::preset_name("Amps/Clean [bright].nam"),
            "Clean [bright]"
        );
        assert_eq!(without_id("Boss MT-2 [96210]"), "Boss MT-2");
        assert_eq!(without_id("Mix []"), "Mix []");
    }
}
