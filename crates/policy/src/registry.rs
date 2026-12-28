//! The policy in the Windows registry, where Group Policy and MDM write it:
//! one value per rule under `HKEY_LOCAL_MACHINE\Software\Policies\Zuse`.
use crate::{document::Entries, place::Read};
use serde_json::Value;
use std::{fmt, ptr};
use windows_registry::{LOCAL_MACHINE, Type};
use windows_sys::Win32::{
    Foundation::{ERROR_SUCCESS, GENERIC_ALL, GENERIC_WRITE, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACE_HEADER, ACL,
        Authorization::{GetSecurityInfo, SE_REGISTRY_KEY},
        CreateWellKnownSid, DACL_SECURITY_INFORMATION, EqualSid, GetAce, INHERIT_ONLY_ACE,
        OWNER_SECURITY_INFORMATION, PSID, SECURITY_MAX_SID_SIZE, WELL_KNOWN_SID_TYPE,
        WinBuiltinAdministratorsSid, WinLocalSystemSid,
    },
    System::Registry::{KEY_CREATE_LINK, KEY_CREATE_SUB_KEY, KEY_SET_VALUE},
};

const NOT_FOUND: u32 = 0x8007_0002;
/// `ACCESS_ALLOWED_ACE_TYPE` and `ACCESS_DENIED_ACE_TYPE`.
const ALLOWED: u8 = 0;
const DENIED: u8 = 1;
/// `DELETE`, `WRITE_DAC` and `WRITE_OWNER`.
const TAKE_OVER: u32 = 0x0001_0000 | 0x0004_0000 | 0x0008_0000;
const WRITES: u32 =
    KEY_SET_VALUE | KEY_CREATE_SUB_KEY | KEY_CREATE_LINK | TAKE_OVER | GENERIC_ALL | GENERIC_WRITE;
/// Windows' own installer service, which owns parts of the registry.
static TRUSTED_INSTALLER: ServiceSid = ServiceSid {
    revision: 1,
    count: 6,
    authority: [0, 0, 0, 0, 0, 5],
    parts: [
        80, 956008885, 3418522649, 1831038044, 1853292631, 2271478464,
    ],
};

#[derive(Clone, Debug)]
pub(crate) struct Key {
    /// A person's own part of the registry, which nobody should trust.
    #[cfg(test)]
    own: bool,
    path: String,
}

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, r"{}\{}", self.hive().1, self.path)
    }
}

impl Key {
    pub fn of_this_computer() -> Self {
        Self {
            #[cfg(test)]
            own: false,
            path: r"Software\Policies\Zuse".into(),
        }
    }

    fn hive(&self) -> (&'static windows_registry::Key, &'static str) {
        #[cfg(test)]
        if self.own {
            return (windows_registry::CURRENT_USER, "HKEY_CURRENT_USER");
        }
        (LOCAL_MACHINE, "HKEY_LOCAL_MACHINE")
    }

    pub fn read(&self) -> Read {
        let key = match self.hive().0.options().read().open(&self.path) {
            Ok(key) => key,
            Err(error) if error.code().0 as u32 == NOT_FOUND => return Read::Missing,
            Err(error) => return Read::Unreadable(format!("It can’t be read: {error}.")),
        };
        match only_administrators_write(&key) {
            Ok(true) => {}
            Ok(false) => {
                return Read::Untrusted(format!(
                    "People who use this computer can change {self}, so this policy doesn’t count. Only administrators may be able to write to it."
                ));
            }
            Err(code) => {
                return Read::Unreadable(format!(
                    "Who can change it can’t be checked (error {code})."
                ));
            }
        }
        entries(&key).map_or_else(
            |error| Read::Unreadable(format!("It can’t be read: {error}.")),
            Read::Entries,
        )
    }
}

fn entries(key: &windows_registry::Key) -> windows_registry::Result<Entries> {
    Ok(key
        .values()?
        .map(|(name, value)| {
            let value = match value.ty() {
                Type::U32 => key.get_u32(&name).map(Value::from),
                Type::String => key.get_string(&name).map(Value::from),
                // It ends with empty entries, which say where the list stops.
                Type::MultiString => key
                    .get_multi_string(&name)
                    .map(|list| list.into_iter().filter(|entry| !entry.is_empty()).collect()),
                _ => Ok(Value::Null),
            };
            (name, value.unwrap_or(Value::Null))
        })
        .collect())
}

/// Whether the key belongs to an administrator and lets nobody else write.
fn only_administrators_write(key: &windows_registry::Key) -> Result<bool, u32> {
    let mut owner: PSID = ptr::null_mut();
    let mut list: *mut ACL = ptr::null_mut();
    let mut descriptor = ptr::null_mut();
    // SAFETY: the key is open; `owner` and `list` point into `descriptor`,
    // which is freed once they were read.
    unsafe {
        let code = GetSecurityInfo(
            key.as_raw(),
            SE_REGISTRY_KEY,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut list,
            ptr::null_mut(),
            &mut descriptor,
        );
        if code != ERROR_SUCCESS {
            return Err(code);
        }
        // No list at all lets everybody in.
        let trusted = !list.is_null() && administrator(owner) && !others_write(list);
        LocalFree(descriptor);
        Ok(trusted)
    }
}

unsafe fn others_write(list: *const ACL) -> bool {
    // SAFETY: a valid list from `GetSecurityInfo`; every entry starts with a
    // header, and an entry that allows access continues as below.
    unsafe {
        (0..u32::from((*list).AceCount)).any(|index| {
            let mut entry = ptr::null_mut();
            if GetAce(list, index, &mut entry) == 0 {
                return true;
            }
            let header = &*entry.cast::<ACE_HEADER>();
            // One for keys below this one only.
            if u32::from(header.AceFlags) & INHERIT_ONLY_ACE != 0 || header.AceType == DENIED {
                return false;
            }
            if header.AceType != ALLOWED {
                return true;
            }
            let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
            (*allowed).Mask & WRITES != 0
                && !administrator(ptr::addr_of_mut!((*allowed).SidStart).cast())
        })
    }
}

unsafe fn administrator(sid: PSID) -> bool {
    // SAFETY: `sid` is valid, and both others are built here.
    unsafe {
        [WinLocalSystemSid, WinBuiltinAdministratorsSid]
            .into_iter()
            .any(|known| is_well_known(sid, known))
            || EqualSid(sid, ptr::addr_of!(TRUSTED_INSTALLER).cast_mut().cast()) != 0
    }
}

unsafe fn is_well_known(sid: PSID, known: WELL_KNOWN_SID_TYPE) -> bool {
    let mut buffer = [0u32; SECURITY_MAX_SID_SIZE as usize / 4];
    let mut size = SECURITY_MAX_SID_SIZE;
    // SAFETY: the buffer is as large as any SID, and aligned like one.
    unsafe {
        CreateWellKnownSid(
            known,
            ptr::null_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        ) != 0
            && EqualSid(sid, buffer.as_mut_ptr().cast()) != 0
    }
}

/// `S-1-5-80-…` laid out as Windows keeps a SID.
#[repr(C)]
struct ServiceSid {
    revision: u8,
    count: u8,
    authority: [u8; 6],
    parts: [u32; 6],
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use windows_registry::CURRENT_USER;

    #[test]
    fn a_key_people_can_write_is_refused() {
        let path = format!(r"Software\ZusePolicyTest{}", std::process::id());
        let key = Key {
            own: true,
            path: path.clone(),
        };
        assert_eq!(key.read(), Read::Missing);
        let created = CURRENT_USER.create(&path).unwrap();
        created.set_u32("sharing", 0).unwrap();
        created
            .set_multi_string("allowedAgents", &["codex", "zuse"])
            .unwrap();
        created.set_string("maxAccess", "ask").unwrap();
        created.set_u64("cloudComputers", 0).unwrap();
        let read = key.read();
        let mut found = entries(&created).unwrap();
        CURRENT_USER.remove_tree(&path).unwrap();
        assert!(matches!(read, Read::Untrusted(_)), "{read:?}");
        found.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            found,
            [
                ("allowedAgents".to_owned(), json!(["codex", "zuse"])),
                ("cloudComputers".to_owned(), json!(null)),
                ("maxAccess".to_owned(), json!("ask")),
                ("sharing".to_owned(), json!(0)),
            ]
        );
    }

    #[test]
    fn what_windows_guards_itself_is_trusted() {
        // Every Windows has it, and only administrators and Windows write it.
        let key = LOCAL_MACHINE.open(r"Software\Policies").unwrap();
        assert_eq!(only_administrators_write(&key), Ok(true));
    }
}
