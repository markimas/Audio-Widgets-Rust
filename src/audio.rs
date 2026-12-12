#![allow(non_snake_case)] // IPolicyConfig keeps Windows' own method names

//! Windows Core Audio: list the output (or input) devices and set the default one.
//! Setting the default uses the same (undocumented but long-stable)
//! IPolicyConfig interface the Windows sound panel itself uses, exactly like
//! the C# code inside the PowerShell version.

use windows::core::{interface, IUnknown, IUnknown_Vtbl, Result, GUID, HRESULT, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::{
    eCapture, eCommunications, eConsole, eMultimedia, eRender, EDataFlow, ERole, IMMDevice, IMMDeviceEnumerator,
    MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL, STGM_READ};

use crate::sys::wide;

#[derive(Clone, Debug)]
pub struct Device {
    pub id: String,
    pub name: String,
}

// Only SetDefaultEndpoint is used; the others just hold their places in the table.
#[interface("F8679F50-850A-41CF-9C72-430F290290C8")]
unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self) -> HRESULT;
    fn GetDeviceFormat(&self) -> HRESULT;
    fn ResetDeviceFormat(&self) -> HRESULT;
    fn SetDeviceFormat(&self) -> HRESULT;
    fn GetProcessingPeriod(&self) -> HRESULT;
    fn SetProcessingPeriod(&self) -> HRESULT;
    fn GetShareMode(&self) -> HRESULT;
    fn SetShareMode(&self) -> HRESULT;
    fn GetPropertyValue(&self) -> HRESULT;
    fn SetPropertyValue(&self) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870AF99C_171D_4F9E_AF0D_E63DF40C2BC9);

/// Which kind of device to work with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Flow {
    /// Speakers, headphones, ... (where sound plays)
    Output,
    /// Microphones, line-in, ... (where sound is recorded)
    Input,
}

impl Flow {
    fn data_flow(self) -> EDataFlow {
        match self {
            Flow::Output => eRender,
            Flow::Input => eCapture,
        }
    }
}

pub struct Audio {
    en: IMMDeviceEnumerator,
    flow: EDataFlow,
}

fn device_id(d: &IMMDevice) -> Option<String> {
    unsafe {
        let p = d.GetId().ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

fn device_name(d: &IMMDevice) -> String {
    unsafe {
        let name = (|| -> Option<String> {
            let store = d.OpenPropertyStore(STGM_READ).ok()?;
            let v = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
            let p = PropVariantToStringAlloc(&v).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })();
        name.unwrap_or_else(|| "(unnamed device)".to_string())
    }
}

impl Audio {
    /// COM must already be started on this thread (CoInitializeEx).
    pub fn new(flow: Flow) -> Result<Audio> {
        let en = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
        Ok(Audio {
            en,
            flow: flow.data_flow(),
        })
    }

    /// Every device of this kind that is plugged in and enabled.
    pub fn list(&self) -> Result<Vec<Device>> {
        let mut out = Vec::new();
        unsafe {
            let col = self.en.EnumAudioEndpoints(self.flow, DEVICE_STATE_ACTIVE)?;
            for i in 0..col.GetCount()? {
                let Ok(d) = col.Item(i) else { continue };
                if let Some(id) = device_id(&d) {
                    out.push(Device {
                        id,
                        name: device_name(&d),
                    });
                }
            }
        }
        Ok(out)
    }

    /// Id of the current default device of this kind, or None if there is none.
    pub fn default_id(&self) -> Option<String> {
        unsafe {
            let d = self.en.GetDefaultAudioEndpoint(self.flow, eConsole).ok()?;
            device_id(&d)
        }
    }

    /// Make a device the default for all three roles (normal sound, games/media, calls).
    pub fn set_default(&self, id: &str) -> Result<()> {
        let w = wide(id);
        unsafe {
            let pc: IPolicyConfig = CoCreateInstance(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL)?;
            for role in [eConsole, eMultimedia, eCommunications] {
                pc.SetDefaultEndpoint(PCWSTR(w.as_ptr()), role).ok()?;
            }
        }
        Ok(())
    }
}
