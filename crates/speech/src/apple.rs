//! The recognizer built into macOS 26 and later. It runs on the device and
//! needs no permission of its own.

/// What the system would listen with.
pub(crate) struct Preferred {
    pub locale: String,
    /// The system already has its model for this language.
    pub installed: bool,
}

#[cfg(target_os = "macos")]
mod native {
    use super::Preferred;
    use anyhow::{Context, Result};
    use std::ffi::{CStr, CString, c_char, c_void};

    unsafe extern "C" {
        fn zuse_speech_preferred(installed: *mut bool) -> *mut c_char;
        fn zuse_speech_open(
            locale: *const c_char,
            vocabulary: *const c_char,
            error: *mut *mut c_char,
        ) -> *mut c_void;
        fn zuse_speech_hear(
            listener: *mut c_void,
            samples: *const f32,
            count: usize,
            error: *mut *mut c_char,
        ) -> *mut c_char;
    }

    /// Takes ownership of a string the Swift side made with `strdup`.
    fn take(text: *mut c_char) -> Option<String> {
        if text.is_null() {
            return None;
        }
        // SAFETY: a NUL-terminated string from `strdup`, freed exactly once.
        unsafe {
            let copy = CStr::from_ptr(text).to_string_lossy().into_owned();
            libc::free(text.cast());
            Some(copy)
        }
    }

    pub(crate) fn preferred() -> Option<Preferred> {
        let mut installed = false;
        // SAFETY: `installed` outlives the call.
        let locale = take(unsafe { zuse_speech_preferred(&mut installed) })?;
        Some(Preferred { locale, installed })
    }

    pub(crate) fn open(
        locale: &str,
        words: Vec<String>,
    ) -> Result<Box<dyn FnMut(&[f32]) -> Result<String>>> {
        let locale = CString::new(locale)?;
        let words = CString::new(
            crate::vocabulary::hints(words)
                .collect::<Vec<_>>()
                .join("\n"),
        )?;
        let mut error = std::ptr::null_mut();
        // SAFETY: both strings and `error` outlive the call. The listener
        // lives until this process ends.
        let listener = unsafe { zuse_speech_open(locale.as_ptr(), words.as_ptr(), &mut error) };
        if listener.is_null() {
            anyhow::bail!(take(error).unwrap_or_else(|| "Speech is unavailable.".into()));
        }
        Ok(Box::new(move |samples| {
            let mut error = std::ptr::null_mut();
            // SAFETY: `samples` is valid for `len` values during the call.
            let text =
                unsafe { zuse_speech_hear(listener, samples.as_ptr(), samples.len(), &mut error) };
            take(text).with_context(|| take(error).unwrap_or_else(|| "No answer.".into()))
        }))
    }
}

#[cfg(target_os = "macos")]
pub(crate) use native::{open, preferred};

#[cfg(not(target_os = "macos"))]
pub(crate) fn preferred() -> Option<Preferred> {
    None
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn open(
    _: &str,
    _: Vec<String>,
) -> anyhow::Result<Box<dyn FnMut(&[f32]) -> anyhow::Result<String>>> {
    anyhow::bail!("This system has no speech recognition of its own.")
}
