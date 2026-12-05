//! Neural amp models (NAM `.nam`, RTNeural keras `.json` / `.aidax`) run
//! through NeuralAudio, built from `native/` by build.rs.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

use anyhow::{anyhow, Result};

// native/nam_wrapper.cpp: no C++ exception crosses it. Every model pointer
// passed is one `pb_nam_load` returned and `pb_nam_free` has not freed.
extern "C" {
    fn pb_nam_load(
        data: *const c_char,
        len: usize,
        extension: *const c_char,
        sample_rate: c_int,
        max_block: c_int,
        error: *mut c_char,
        error_len: usize,
    ) -> *mut c_void;
    fn pb_nam_free(model: *mut c_void);
    fn pb_nam_process(model: *mut c_void, input: *const f32, output: *mut f32, frames: usize);
    fn pb_nam_sample_rate(model: *mut c_void) -> f32;
    fn pb_nam_input_level_dbu(model: *mut c_void) -> f32;
    fn pb_nam_output_adjustment(model: *mut c_void) -> f32;
    fn pb_nam_has_quality(model: *mut c_void) -> bool;
    fn pb_nam_set_quality(model: *mut c_void, quality: f32);
}

/// Quality values of the block's Quality control
pub const QUALITY_FULL: f32 = 1.0;
pub const QUALITY_LIGHT: f32 = 0.0;

/// The interface input level (see [`super::interface_level`]), as f32
/// bits: read by every neural block on the audio thread, so a change
/// applies to the blocks playing
static INTERFACE_INPUT_DBU: AtomicU32 = AtomicU32::new(0x4140_0000); // 12.0

/// Level (dBu) at which the audio interface input reaches 0 dBFS
pub fn interface_input_dbu() -> f32 {
    f32::from_bits(INTERFACE_INPUT_DBU.load(Ordering::Relaxed))
}

/// Set the interface input level (dBu), kept in range. The blocks playing
/// follow it from their next run. Real-time safe.
pub fn set_interface_input_dbu(dbu: f32) {
    let dbu = super::interface_level::clamp(dbu);
    INTERFACE_INPUT_DBU.store(dbu.to_bits(), Ordering::Relaxed);
}

/// A loaded model, ready to process audio
pub struct NamModel {
    handle: *mut c_void,
    max_block: usize,
    has_quality: bool,
    /// Calibration of the capture, read once at load
    input_level_dbu: Option<f32>,
    output_adjustment_db: f32,
}

// SAFETY: the C++ model has no thread affinity; `&mut self` makes every
// call that changes it exclusive.
unsafe impl Send for NamModel {}

impl NamModel {
    /// Load and prewarm a model. Not real-time safe.
    pub fn load(path: &Path, sample_rate: f32, max_block: usize) -> Result<Self> {
        let text = read_model_text(path)
            .map_err(|e| anyhow!("Cannot load model {}: {e}", path.display()))?;
        // The loader picks the format from the extension, dot included
        let extension = path
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy().to_lowercase()))
            .unwrap_or_default();
        let c_extension = CString::new(extension)
            .map_err(|_| anyhow!("Invalid model path {}", path.display()))?;
        let mut error = [0 as c_char; 512];
        // SAFETY: `text.len()` bytes at `text`, a NUL-terminated extension,
        // and an error buffer of its length
        let handle = unsafe {
            pb_nam_load(
                text.as_ptr().cast(),
                text.len(),
                c_extension.as_ptr(),
                sample_rate.round() as c_int,
                max_block as c_int,
                error.as_mut_ptr(),
                error.len(),
            )
        };
        if handle.is_null() {
            let bytes: Vec<u8> = error.iter().map(|c| *c as u8).collect();
            let message = CStr::from_bytes_until_nul(&bytes)
                .map_or_else(|_| "unknown error".into(), CStr::to_string_lossy);
            return Err(anyhow!("Cannot load model {}: {message}", path.display()));
        }
        // SAFETY: a model just loaded
        let has_quality = unsafe { pb_nam_has_quality(handle) };
        // SAFETY: as above
        let input_level_dbu = unsafe { pb_nam_input_level_dbu(handle) };
        // SAFETY: as above
        let output_adjustment_db = unsafe { pb_nam_output_adjustment(handle) };
        Ok(Self {
            handle,
            max_block,
            has_quality,
            input_level_dbu: input_level_dbu.is_finite().then_some(input_level_dbu),
            output_adjustment_db,
        })
    }

    /// Process `input` into `output` (same length, at most `max_block`)
    pub fn process(&mut self, input: &[f32], output: &mut [f32]) {
        let frames = input.len().min(output.len()).min(self.max_block);
        // SAFETY: a live model; both buffers hold `frames` samples, at most
        // the block size it was loaded for
        unsafe { pb_nam_process(self.handle, input.as_ptr(), output.as_mut_ptr(), frames) }
    }

    /// True if the model holds several sizes to switch between
    pub fn has_quality(&self) -> bool {
        self.has_quality
    }

    /// Use the full model (1) or a lighter one (down to 0). Real-time safe;
    /// does nothing on a model without sizes.
    pub fn set_quality(&mut self, quality: f32) {
        if self.has_quality {
            // SAFETY: a live model
            unsafe { pb_nam_set_quality(self.handle, quality.clamp(0.0, 1.0)) }
        }
    }

    /// Sample rate the model was trained at, if known
    pub fn sample_rate(&self) -> Option<f32> {
        // SAFETY: a live model
        let rate = unsafe { pb_nam_sample_rate(self.handle) };
        (rate > 0.0).then_some(rate)
    }

    /// Level (dBu) that reached 0 dBFS on the interface the capture was
    /// made with, if the file says
    pub fn input_level_dbu(&self) -> Option<f32> {
        self.input_level_dbu
    }

    /// Input gain (dB) making a signal through an interface reaching 0 dBFS
    /// at `interface_dbu` hit the model as hard as it hit the captured gear
    /// (0 for a model that does not give its level)
    pub fn input_adjustment_db(&self, interface_dbu: f32) -> f32 {
        self.input_level_dbu
            .map_or(0.0, |level| interface_dbu - level)
    }

    /// Output gain (dB) bringing the model to a standard loudness
    pub fn output_adjustment_db(&self) -> f32 {
        self.output_adjustment_db
    }
}

/// True if the model file holds several sizes of its capture (a packed A2
/// file from TONE3000), so its block can offer a lighter one. Reads the
/// whole file: not for the audio thread.
pub fn file_has_quality(path: &Path) -> bool {
    #[derive(serde::Deserialize)]
    struct Header {
        architecture: String,
    }
    read_model_text(path)
        .ok()
        .and_then(|text| serde_json::from_slice::<Header>(&text).ok())
        .is_some_and(|h| h.architecture == "SlimmableContainer")
}

/// The JSON text of a model file, as UTF-8 without a byte order mark.
/// Files saved as UTF-16 (Windows PowerShell 5.1 `Out-File` and
/// `Set-Content` write it) are converted; other files that cannot hold a
/// model get an error naming what they are, since the JSON parser only
/// says "parse error at line 1, column 1" for all of them.
fn read_model_text(path: &Path) -> Result<Vec<u8>> {
    let data = std::fs::read(path)?;
    decode_model_text(data)
}

fn decode_model_text(data: Vec<u8>) -> Result<Vec<u8>> {
    match data.as_slice() {
        [] => Err(anyhow!("the file is empty")),
        [0x1f, 0x8b, ..] => Err(anyhow!(
            "the file is compressed with gzip: decompress it first"
        )),
        [b'P', b'K', 0x03, 0x04, ..] => Err(anyhow!(
            "the file is a zip archive: extract the model from it first"
        )),
        [0x00, 0x00, 0xfe, 0xff, ..] | [0xff, 0xfe, 0x00, 0x00, ..] => {
            Err(anyhow!("the file is UTF-32 text: save it as UTF-8"))
        }
        [0xef, 0xbb, 0xbf, rest @ ..] => Ok(rest.to_vec()),
        [0xff, 0xfe, rest @ ..] => utf16_to_utf8(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16_to_utf8(rest, u16::from_be_bytes),
        // UTF-16 without a byte order mark: a JSON text starts with ASCII
        [first, 0x00, ..] if *first != 0 => utf16_to_utf8(&data, u16::from_le_bytes),
        [0x00, second, ..] if *second != 0 => utf16_to_utf8(&data, u16::from_be_bytes),
        _ if data.trim_ascii_start().first() == Some(&b'<') => Err(anyhow!(
            "the file is a web page, not a model: download it again"
        )),
        _ => Ok(data),
    }
}

fn utf16_to_utf8(data: &[u8], unit: fn([u8; 2]) -> u16) -> Result<Vec<u8>> {
    // An odd last byte is dropped, as by any UTF-16 reader
    let (pairs, _) = data.as_chunks::<2>();
    let units = pairs.iter().map(|pair| unit(*pair));
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map(String::into_bytes)
        .map_err(|_| anyhow!("the file is not valid UTF-16 text"))
}

impl Drop for NamModel {
    fn drop(&mut self) {
        // SAFETY: freed once, here; nothing uses it after
        unsafe { pb_nam_free(self.handle) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn example(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("third_party/NeuralAudio/deps/NeuralAmpModelerCore/example_models")
            .join(name)
    }

    fn sine(frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| 0.3 * (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin())
            .collect()
    }

    fn check_model(name: &str) {
        let mut model = NamModel::load(&example(name), 48000.0, 128).unwrap();
        let input = sine(128);
        let mut output = vec![0.0; 128];
        // Let the receptive field fill up
        for _ in 0..20 {
            model.process(&input, &mut output);
        }
        assert!(output.iter().all(|s| s.is_finite()));
        assert!(
            output.iter().any(|s| s.abs() > 1e-4),
            "{name} output is silent"
        );
    }

    #[test]
    fn processes_wavenet_model() {
        check_model("wavenet.nam");
    }

    #[test]
    fn processes_lstm_model() {
        check_model("lstm.nam");
    }

    #[test]
    fn switches_the_size_of_a_packed_model() {
        let path = example("slimmable_container.nam");
        assert!(file_has_quality(&path));
        assert!(!file_has_quality(&example("wavenet.nam")));
        assert!(!file_has_quality(Path::new("/nonexistent/amp.nam")));

        let mut model = NamModel::load(&path, 48000.0, 128).unwrap();
        assert!(model.has_quality());
        let input = sine(128);
        let mut output = vec![0.0; 128];
        for quality in [QUALITY_LIGHT, QUALITY_FULL, QUALITY_LIGHT] {
            model.set_quality(quality);
            for _ in 0..20 {
                model.process(&input, &mut output);
            }
            assert!(output.iter().all(|s| s.is_finite()));
            assert!(output.iter().any(|s| s.abs() > 1e-4));
        }

        // Without sizes, the quality is ignored
        let mut plain = NamModel::load(&example("wavenet.nam"), 48000.0, 128).unwrap();
        assert!(!plain.has_quality());
        plain.set_quality(QUALITY_LIGHT);
    }

    #[test]
    fn calibrates_the_input_from_the_capture_level() {
        // Captured through an interface reaching 0 dBFS at +18.3 dBu
        let model = NamModel::load(&example("wavenet.nam"), 48000.0, 128).unwrap();
        assert_eq!(model.input_level_dbu(), Some(18.3));
        assert!((model.input_adjustment_db(18.3)).abs() < 1e-4);
        // The default +12 dBu: as before the level could be set
        assert!((model.input_adjustment_db(12.0) + 6.3).abs() < 1e-4);
        // A hotter interface needs more gain to hit the model as hard
        assert!((model.input_adjustment_db(24.0) - 5.7).abs() < 1e-4);
        assert!((model.output_adjustment_db() - (-18.0 + 20.0207)).abs() < 1e-3);

        // No level in the file: nothing to calibrate against
        let unknown = NamModel::load(&example("slimmable_container.nam"), 48000.0, 128).unwrap();
        assert_eq!(unknown.input_level_dbu(), None);
        assert_eq!(unknown.input_adjustment_db(4.0), 0.0);
    }

    #[test]
    fn starts_at_the_default_interface_level() {
        // Tests run in parallel: the shared level is only read
        assert_eq!(
            interface_input_dbu(),
            super::super::interface_level::DEFAULT
        );
    }

    #[test]
    fn reports_load_errors() {
        let missing = NamModel::load(Path::new("/nonexistent/amp.nam"), 48000.0, 128);
        assert!(missing.is_err());

        let dir = std::env::temp_dir().join("pedalboard-nam-test");
        std::fs::create_dir_all(&dir).unwrap();
        let bad = dir.join("broken.nam");
        std::fs::write(&bad, "{ not json").unwrap();
        let error = NamModel::load(&bad, 48000.0, 128).err().unwrap();
        assert!(error.to_string().contains("broken.nam"));
        assert!(error.to_string().contains("invalid model file"));

        let empty = dir.join("empty.nam");
        std::fs::write(&empty, "").unwrap();
        let error = NamModel::load(&empty, 48000.0, 128).err().unwrap();
        assert!(error.to_string().contains("empty"));
    }

    #[test]
    fn names_files_that_cannot_hold_a_model() {
        let error = |data: &[u8]| decode_model_text(data.to_vec()).unwrap_err().to_string();
        assert!(error(&[0x1f, 0x8b, 0x08, 0x00]).contains("gzip"));
        assert!(error(b"PK\x03\x04rest").contains("zip"));
        assert!(error(&[0xff, 0xfe, 0x00, 0x00, b'{', 0, 0, 0]).contains("UTF-32"));
        assert!(error(b"\n  <!DOCTYPE html><html>").contains("web page"));
        assert!(error(&[0xff, 0xfe, 0x00, 0xd8]).contains("UTF-16"));
    }

    #[test]
    fn loads_a_model_saved_as_utf16_or_with_a_bom() {
        let source = example("slimmable_container.nam");
        let text = std::fs::read_to_string(&source).unwrap();
        let dir = std::env::temp_dir().join("pedalboard-nam-encodings");
        std::fs::create_dir_all(&dir).unwrap();

        let utf16le: Vec<u8> = [0xff, 0xfe]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let utf16be_no_bom: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let utf8_bom: Vec<u8> = [0xef, 0xbb, 0xbf].into_iter().chain(text.bytes()).collect();

        for (name, data) in [
            ("utf16le.nam", utf16le),
            ("utf16be.nam", utf16be_no_bom),
            ("utf8-bom.nam", utf8_bom),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, data).unwrap();
            assert!(file_has_quality(&path), "{name}");
            let model = NamModel::load(&path, 48000.0, 128);
            assert!(model.is_ok_and(|m| m.has_quality()), "{name}");
        }
    }
}
