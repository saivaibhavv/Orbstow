//! Makes MP4 copies of films and music that no browser plays, with the converter of Windows.

use std::path::Path;

use tokio_util::sync::CancellationToken;

use crate::error::{TdError, TdResult};

const FILMS: [&str; 8] = ["avi", "wmv", "asf", "divx", "mpg", "mpeg", "3gp", "3g2"];
const SOUNDS: [&str; 1] = ["wma"];

fn ending(name: &str) -> String {
    let e = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    e.unwrap_or_default()
}

/// True for formats that browsers do not know and Windows can read.
pub fn needs_copy(name: &str) -> bool {
    let e = ending(name);
    FILMS.contains(&e.as_str()) || SOUNDS.contains(&e.as_str())
}

/// Blocks until `to` is complete. `progress` gets percent. An error that is not `Cancelled` means
/// that Windows does not understand the file.
#[cfg(windows)]
pub fn to_mp4(from: &Path, to: &Path, progress: impl Fn(f64), cancel: &CancellationToken) -> TdResult<()> {
    use std::sync::{Arc, Mutex};
    use windows::core::HSTRING;
    use windows::Media::MediaProperties::{AudioEncodingQuality, MediaEncodingProfile, VideoEncodingQuality};
    use windows::Media::Transcoding::MediaTranscoder;
    use windows::Storage::StorageFile;
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};
    use windows_future::{AsyncActionProgressHandler, AsyncStatus};

    let sound = SOUNDS.contains(&ending(&from.to_string_lossy()).as_str());
    std::fs::File::create(to)?;
    let run = || -> windows::core::Result<Option<()>> {
        // SAFETY: a plain call. It fails harmlessly when this thread is set up already.
        let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        let open = |p: &Path| StorageFile::GetFileFromPathAsync(&HSTRING::from(p))?.join();
        let profile = match sound {
            true => MediaEncodingProfile::CreateM4a(AudioEncodingQuality::High)?,
            false => MediaEncodingProfile::CreateMp4(VideoEncodingQuality::Auto)?,
        };
        let ready = MediaTranscoder::new()?
            .PrepareFileTranscodeAsync(&open(from)?, &open(to)?, &profile)?
            .join()?;
        if !ready.CanTranscode()? {
            return Ok(None);
        }
        let work = ready.TranscodeAsync()?;
        let percent = Arc::new(Mutex::new(0.0));
        let seen = percent.clone();
        work.SetProgress(&AsyncActionProgressHandler::new(move |_, p| {
            *seen.lock().unwrap() = *p;
            Ok(())
        }))?;
        while work.Status()? == AsyncStatus::Started {
            if cancel.is_cancelled() {
                work.Cancel()?;
            }
            progress(*percent.lock().unwrap());
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        work.GetResults().map(Some)
    };
    let r = run();
    if cancel.is_cancelled() {
        return Err(TdError::Cancelled);
    }
    match r {
        Ok(Some(())) => Ok(()),
        Ok(None) => Err(TdError::InvalidInput("Windows cannot convert this format".into())),
        Err(e) => Err(TdError::InvalidInput(format!("Windows cannot convert this file: {e}"))),
    }
}

#[cfg(not(windows))]
pub fn to_mp4(_: &Path, _: &Path, _: impl Fn(f64), _: &CancellationToken) -> TdResult<()> {
    Err(TdError::InvalidInput("Only Windows can convert this format".into()))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// One second of silence as an uncompressed AVI would need a codec, so a WAV file named `.wma`
    /// has to do: Windows looks at the content.
    fn silence() -> Vec<u8> {
        let data = vec![0u8; 16_000 * 2];
        let mut w = Vec::new();
        w.extend(b"RIFF");
        w.extend((36 + data.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        for v in [1u16, 1] {
            w.extend(v.to_le_bytes());
        }
        w.extend(16_000u32.to_le_bytes());
        w.extend(32_000u32.to_le_bytes());
        for v in [2u16, 16] {
            w.extend(v.to_le_bytes());
        }
        w.extend(b"data");
        w.extend((data.len() as u32).to_le_bytes());
        w.extend(data);
        w
    }

    #[test]
    fn knows_what_browsers_do_not_play() {
        for yes in ["Old.AVI", "a.b.wmv", "x.wma", "dvd.mpg"] {
            assert!(needs_copy(yes), "{yes}");
        }
        for no in ["Film.mkv", "a.mp4", "avi", "x.pdf"] {
            assert!(!needs_copy(no), "{no}");
        }
    }

    #[test]
    fn damaged_files_are_an_error_and_not_a_crash() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("x.avi"), dir.path().join("x.mp4"));
        std::fs::write(&from, b"this is no film").unwrap();
        assert!(matches!(
            to_mp4(&from, &to, |_| {}, &CancellationToken::new()),
            Err(TdError::InvalidInput(_))
        ));
    }

    /// Server editions of Windows, as on build machines, come without the converter.
    #[test]
    #[ignore = "needs the media features of Windows"]
    fn makes_an_mp4() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("x.wma"), dir.path().join("x.mp4"));
        std::fs::write(&from, silence()).unwrap();
        to_mp4(&from, &to, |_| {}, &CancellationToken::new()).unwrap();
        assert_eq!(&std::fs::read(&to).unwrap()[4..8], b"ftyp");
    }
}
