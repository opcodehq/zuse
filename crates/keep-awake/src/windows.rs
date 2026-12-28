//! Windows keeps a power request for as long as its handle is open and lists
//! it under our name in `powercfg /requests`.
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    SYSTEM_POWER_STATUS,
};
use windows_sys::Win32::System::SystemServices::POWER_REQUEST_CONTEXT_VERSION;
use windows_sys::Win32::System::Threading::{
    POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0,
};

use crate::{NAME, REASON, Refused};

const UNPLUGGED: u8 = 0;

/// Closing the handle ends the request.
#[derive(Debug)]
pub(crate) struct Hold(#[allow(dead_code)] OwnedHandle);

impl Hold {
    pub(crate) fn active(&mut self) -> bool {
        true
    }
}

pub(crate) fn hold() -> Result<Hold, Refused> {
    let refused = || Refused::Unavailable(std::io::Error::last_os_error().to_string());
    let mut reason: Vec<u16> = format!("{NAME}: {REASON}\0").encode_utf16().collect();
    let context = REASON_CONTEXT {
        Version: POWER_REQUEST_CONTEXT_VERSION,
        Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
        Reason: REASON_CONTEXT_0 {
            SimpleReasonString: reason.as_mut_ptr(),
        },
    };
    // SAFETY: Windows copies the reason during the call. The handle is ours
    // alone from then on.
    let request = unsafe { PowerCreateRequest(&context) };
    if request.is_null() || request == INVALID_HANDLE_VALUE {
        return Err(refused());
    }
    // SAFETY: a valid handle nothing else closes.
    let request = unsafe { OwnedHandle::from_raw_handle(request) };
    // SAFETY: the handle is open.
    if unsafe { PowerSetRequest(request.as_raw_handle(), PowerRequestSystemRequired) } == 0 {
        return Err(refused());
    }
    Ok(Hold(request))
}

pub(crate) fn on_battery() -> bool {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid place for the answer.
    let read = unsafe { GetSystemPowerStatus(&mut status) } != 0;
    read && status.ACLineStatus == UNPLUGGED
}
