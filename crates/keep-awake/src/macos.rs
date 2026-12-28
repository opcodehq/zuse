//! macOS keeps a power assertion for as long as its owner lives and lists it
//! under our name in `pmset -g assertions`.
use core_foundation::base::{CFType, TCFType};
use core_foundation::string::{CFString, CFStringRef};
use std::os::raw::c_void;

use crate::{NAME, REASON, Refused};

const LEVEL_ON: u32 = 255;
const SUCCESS: i32 = 0;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPMAssertionCreateWithName(
        kind: CFStringRef,
        level: u32,
        name: CFStringRef,
        id: *mut u32,
    ) -> i32;
    fn IOPMAssertionRelease(id: u32) -> i32;
    fn IOPSCopyPowerSourcesInfo() -> *const c_void;
    fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> CFStringRef;
}

#[derive(Debug)]
pub(crate) struct Hold(u32);

impl Hold {
    pub(crate) fn active(&mut self) -> bool {
        true
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        // SAFETY: the id came from a successful create and is released once.
        unsafe { IOPMAssertionRelease(self.0) };
    }
}

pub(crate) fn hold() -> Result<Hold, Refused> {
    let kind = CFString::from_static_string("PreventUserIdleSystemSleep");
    let name = CFString::new(&format!("{NAME}: {REASON}"));
    let mut id = 0;
    // SAFETY: both strings outlive the call, and `id` is a valid place for it.
    let result = unsafe {
        IOPMAssertionCreateWithName(
            kind.as_concrete_TypeRef(),
            LEVEL_ON,
            name.as_concrete_TypeRef(),
            &mut id,
        )
    };
    if result == SUCCESS {
        Ok(Hold(id))
    } else {
        Err(Refused::Unavailable(format!("IOKit error {result:#x}")))
    }
}

pub(crate) fn on_battery() -> bool {
    // SAFETY: a copy is ours to release, which `CFType` does. The name belongs
    // to the snapshot, so it is retained while the snapshot is alive.
    unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            return false;
        }
        let snapshot = CFType::wrap_under_create_rule(snapshot);
        let source = IOPSGetProvidingPowerSourceType(snapshot.as_CFTypeRef());
        !source.is_null() && CFString::wrap_under_get_rule(source) == "Battery Power"
    }
}
