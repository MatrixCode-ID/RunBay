//! Per-user profile configuration persistence.

use anyhow::{Context, Result};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::*;
use windows::core::HSTRING;

use crate::data::profiles::Persistence;

/// Registry storage under HKCU.
pub struct Registry(HSTRING);

impl Registry {
    /// Addresses the production profile configuration.
    pub fn production() -> Self {
        Self::new(r"Software\RunBay")
    }

    /// Addresses a specific subkey under HKCU.
    pub fn new(key: &str) -> Self {
        Self(HSTRING::from(key))
    }
}

fn name(backup: bool) -> HSTRING {
    HSTRING::from(if backup {
        "ConfigurationBackup"
    } else {
        "Configuration"
    })
}

impl Persistence for Registry {
    fn read(&self, backup: bool) -> Result<Option<String>> {
        let name = name(backup);
        let mut size = 0;
        // SAFETY: obtain the required byte count and provide a buffer of that size.
        unsafe {
            let status = RegGetValueW(
                HKEY_CURRENT_USER,
                &self.0,
                &name,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            );
            if matches!(status, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND) {
                return Ok(None);
            }
            status
                .ok()
                .context("cannot read the RunBay Registry configuration")?;
            let mut data = vec![0u16; (size as usize).div_ceil(2)];
            RegGetValueW(
                HKEY_CURRENT_USER,
                &self.0,
                &name,
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
            .ok()
            .context("cannot read the RunBay Registry configuration")?;
            data.truncate(size as usize / 2);
            Ok(Some(String::from_utf16(
                data.strip_suffix(&[0]).unwrap_or(&data),
            )?))
        }
    }

    fn write(&self, backup: bool, value: &str) -> Result<()> {
        let data: Vec<_> = value.encode_utf16().chain([0]).collect();
        // SAFETY: the terminated string lives through the call and the length is in bytes.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &self.0,
                &name(backup),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2).try_into()?,
            )
            .ok()
            .context("cannot write the RunBay Registry configuration")
        }
    }
}
