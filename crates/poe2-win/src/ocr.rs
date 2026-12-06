//! Native WinRT `Windows.Media.Ocr` bridge implementing `poe2_core::engine::OcrProvider`.
//! Feeds BGRA bytes directly into `SoftwareBitmap` (zero PNG roundtrip), serialized by a Mutex.

use poe2_core::engine::OcrProvider;
use poe2_cv::ImageBgr;
use std::sync::Mutex;

pub struct WinRtOcr {
    lock: Mutex<()>,
    language: Mutex<String>,
}

impl WinRtOcr {
    pub fn new(language: impl Into<String>) -> Self {
        Self {
            lock: Mutex::new(()),
            language: Mutex::new(language.into()),
        }
    }

    /// Update the active OCR language (`"en"` / `"de"`) at runtime without restarting.
    pub fn set_language(&self, lang: impl Into<String>) {
        let mut guard = self.language.lock().unwrap_or_else(|e| e.into_inner());
        *guard = lang.into();
    }

    pub fn language(&self) -> String {
        self.language
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[cfg(windows)]
impl OcrProvider for WinRtOcr {
    fn recognize_lines(&self, bgr: &ImageBgr) -> anyhow::Result<Vec<String>> {
        use windows::Globalization::Language;
        use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine;
        use windows::Storage::Streams::DataWriter;
        use windows::core::HSTRING;

        let _guard = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        if bgr.is_empty() {
            return Ok(Vec::new());
        }

        let current_lang = self.language();
        let lang_tag = match current_lang.as_str() {
            "de" => "de-DE",
            _ => "en-US",
        };
        let lang = Language::CreateLanguage(&HSTRING::from(lang_tag))?;
        let engine = OcrEngine::TryCreateFromLanguage(&lang)
            .or_else(|_| OcrEngine::TryCreateFromUserProfileLanguages())?;

        // Convert BGR -> BGRA (opaque) directly into WinRT IBuffer
        let mut bgra = Vec::with_capacity(bgr.width * bgr.height * 4);
        for p in bgr.data.chunks_exact(3) {
            bgra.push(p[0]);
            bgra.push(p[1]);
            bgra.push(p[2]);
            bgra.push(255);
        }
        let writer = DataWriter::new()?;
        writer.WriteBytes(&bgra)?;
        let ibuf = writer.DetachBuffer()?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(
            &ibuf,
            BitmapPixelFormat::Bgra8,
            bgr.width as i32,
            bgr.height as i32,
        )?;
        let result = engine.RecognizeAsync(&bmp)?.join()?;
        let lines_vec = result.Lines()?;
        let mut out = Vec::with_capacity(lines_vec.Size()? as usize);
        for i in 0..lines_vec.Size()? {
            let line = lines_vec.GetAt(i)?;
            out.push(line.Text()?.to_string());
        }
        Ok(out)
    }
}

#[cfg(not(windows))]
impl OcrProvider for WinRtOcr {
    fn recognize_lines(&self, _bgr: &ImageBgr) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}
