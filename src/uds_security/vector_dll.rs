//! Vector SeedKey DLL provider.
//!
//! Loads a Vector SeedKey/Keygen DLL (`.dll`) on Windows x64 and resolves
//! `GenerateKeyExOpt` (preferred) or `GenerateKeyEx`. On non-Windows platforms
//! construction always fails with a clear [`SecurityError::UnsupportedPlatform`].

use std::ffi::CString;
use std::path::PathBuf;

use crate::uds_security::{KeyGenRequest, SeedKeyProvider, SecurityError};

/// Signature of the Vector SeedKey exports:
/// `DWORD GenerateKeyEx(char *oVariant, char *oOptions, BYTE *ioSeed,
/// DWORD ioSeedLen, BYTE *oKey, DWORD *ioKeySize)`
type GenerateKeyExFn = unsafe extern "C" fn(
    variant: *const std::os::raw::c_char,
    options: *const std::os::raw::c_char,
    seed: *const u8,
    seed_len: u32,
    key: *mut u8,
    key_len: *mut u32,
) -> u32;

pub struct VectorDllProvider {
    path: PathBuf,
    #[cfg(target_os = "windows")]
    lib: libloading::Library,
    #[cfg(target_os = "windows")]
    generate_key: GenerateKeyExFn,
}

impl VectorDllProvider {
    pub fn new(path: PathBuf) -> Result<Self, SecurityError> {
        #[cfg(target_os = "windows")]
        {
            let lib = unsafe { libloading::Library::new(&path) }.map_err(|e| {
                let is_bad_exe_format = std::error::Error::source(&e)
                    .and_then(|source| source.source())
                    .and_then(|io_error| io_error.downcast_ref::<std::io::Error>())
                    .and_then(|io| io.raw_os_error())
                    == Some(193);
                if is_bad_exe_format {
                    SecurityError::UnsupportedPlatform(
                        "32-bit SeedKey DLL cannot be loaded in 64-bit application. \
                         Use a 64-bit Vector DLL or Python key script."
                            .to_string(),
                    )
                } else {
                    SecurityError::InvalidDll(format!(
                        "Failed to load SeedKey DLL at {}: {e}",
                        path.display()
                    ))
                }
            })?;

            let generate_key = unsafe {
                let symbol: libloading::Symbol<'_, GenerateKeyExFn> = lib
                    .get(b"GenerateKeyExOpt")
                    .or_else(|_| lib.get(b"GenerateKeyEx"))
                    .map_err(|_| {
                        SecurityError::InvalidDll(
                            "Missing GenerateKeyEx / GenerateKeyExOpt exports in SeedKey DLL"
                                .to_string(),
                        )
                    })?;
                *symbol
            };

            Ok(Self {
                path,
                lib,
                generate_key,
            })
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = path;
            Err(SecurityError::UnsupportedPlatform(
                "Vector SeedKey DLLs require Windows x64".to_string(),
            ))
        }
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(target_os = "windows")]
impl SeedKeyProvider for VectorDllProvider {
    fn generate_key(&self, req: &KeyGenRequest) -> Result<Vec<u8>, SecurityError> {
        let variant = to_cstring(&req.variant, "variant")?;
        let options = to_cstring(req.options.as_deref().unwrap_or(""), "options")?;
        let seed = &req.seed;

        let mut key_buf = vec![0u8; req.max_key_size.max(64)];
        let mut actual_key_len: u32 = 0;

        let result = unsafe {
            (self.generate_key)(
                variant.as_ptr(),
                options.as_ptr(),
                seed.as_ptr(),
                seed.len() as u32,
                key_buf.as_mut_ptr(),
                &mut actual_key_len,
            )
        };

        match result {
            0 => {}
            1 => {
                return Err(SecurityError::Provider(
                    "KGRE_VariantInvalid: the variant string is unknown to the SeedKey DLL"
                        .to_string(),
                ))
            }
            2 => {
                return Err(SecurityError::Provider(
                    "KGRE_SecurityLevelInvalid: the security level is not supported by the DLL"
                        .to_string(),
                ))
            }
            3 => {
                return Err(SecurityError::Provider(
                    "KGRE_KeyGenerationFailed: the SeedKey DLL failed to compute the key"
                        .to_string(),
                ))
            }
            4 => {
                return Err(SecurityError::Provider(
                    "KGRE_KeyBufferTooSmall: increase max_key_size"
                        .to_string(),
                ))
            }
            code => {
                return Err(SecurityError::Provider(format!(
                    "VKeyGenResultEx returned undocumented code {code}"
                )))
            }
        }

        let actual_len = actual_key_len as usize;
        let safe_len = actual_len.min(key_buf.len());
        key_buf.truncate(safe_len);
        Ok(key_buf)
    }

    fn name(&self) -> &str {
        "Vector DLL"
    }
}

#[cfg(not(target_os = "windows"))]
impl SeedKeyProvider for VectorDllProvider {
    fn generate_key(&self, _req: &KeyGenRequest) -> Result<Vec<u8>, SecurityError> {
        Err(SecurityError::UnsupportedPlatform(
            "Vector SeedKey DLLs require Windows x64".to_string(),
        ))
    }

    fn name(&self) -> &str {
        "Vector DLL"
    }
}

fn to_cstring(text: &str, field: &str) -> Result<CString, SecurityError> {
    CString::new(text).map_err(|_| {
        SecurityError::InvalidDll(format!("SeedKey DLL {field} string contains a NUL byte"))
    })
}

#[cfg(test)]
#[cfg(target_os = "windows")]
mod windows_tests {
    use super::*;

    #[test]
    fn missing_dll_returns_invalid_dll_error() {
        let err = VectorDllProvider::new(PathBuf::from(
            "C:\\nonexistent\\test_seedkey.dll",
        ))
        .unwrap_err();
        assert!(matches!(err, SecurityError::InvalidDll(_)));
    }

    #[test]
    fn unsupported_platform_message_mentions_64_bit() {
        let err = SecurityError::UnsupportedPlatform(
            "32-bit SeedKey DLL cannot be loaded in 64-bit application. \
             Use a 64-bit Vector DLL or Python key script."
                .to_string(),
        );
        assert!(err.to_string().contains("64-bit"));
    }
}

#[cfg(not(target_os = "windows"))]
mod non_windows_stub_test {
    use super::*;

    #[test]
    fn vector_dll_provider_fails_on_non_windows() {
        let err = match VectorDllProvider::new(PathBuf::from("whatever.dll")) {
            Ok(_) => panic!("expected provider construction to fail on non-Windows"),
            Err(e) => e,
        };
        assert!(matches!(err, SecurityError::UnsupportedPlatform(_)));
        assert!(err
            .to_string()
            .contains("Vector SeedKey DLLs require Windows x64"));
    }
}
