//! Passwords in the Windows Credential Manager, under the account of the user.

use std::io;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

pub fn read(name: &str) -> Option<String> {
    let name = wide(name);
    let mut found: *mut CREDENTIALW = null_mut();
    // SAFETY: on success Windows returns a valid credential, freed after copying the secret.
    unsafe {
        if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut found) == 0 {
            return None;
        }
        let credential = &*found;
        let secret = match credential.CredentialBlobSize as usize {
            0 => Vec::new(),
            size => std::slice::from_raw_parts(credential.CredentialBlob, size).to_vec(),
        };
        CredFree(found.cast());
        String::from_utf8(secret).ok()
    }
}

pub fn write(name: &str, secret: &str) -> io::Result<()> {
    let mut target = wide(name);
    let mut user = wide("piggyterm");
    let mut blob = secret.as_bytes().to_vec();
    // SAFETY: plain data, valid when zeroed. The pointers outlive the call, which copies them.
    let done = unsafe {
        let mut credential: CREDENTIALW = std::mem::zeroed();
        credential.Type = CRED_TYPE_GENERIC;
        credential.TargetName = target.as_mut_ptr();
        credential.UserName = user.as_mut_ptr();
        credential.CredentialBlob = blob.as_mut_ptr();
        credential.CredentialBlobSize = blob.len() as u32;
        credential.Persist = CRED_PERSIST_LOCAL_MACHINE;
        CredWriteW(&credential, 0)
    };
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

pub fn delete(name: &str) -> io::Result<()> {
    // SAFETY: valid string.
    if unsafe { CredDeleteW(wide(name).as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
        return Ok(());
    }
    match io::Error::last_os_error() {
        e if e.raw_os_error() == Some(ERROR_NOT_FOUND as i32) => Ok(()),
        e => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_are_stored_and_removed() {
        let name = format!("piggyterm-test-{}", std::process::id());
        assert_eq!(read(&name), None);
        write(&name, "pässword").unwrap();
        let stored = read(&name);
        delete(&name).unwrap();
        assert_eq!(stored.as_deref(), Some("pässword"));
        assert_eq!(read(&name), None);
        delete(&name).unwrap();
    }
}
