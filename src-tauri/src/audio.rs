// Soul-SG V1-11-R-SG — Windows Audio Endpoints & Honest WASAPI Exclusive Status
// Enumerates REAL active Windows render endpoints via Win32 MMDevice COM API
// (`IMMDeviceEnumerator`). Never falsely claims Exclusive mode is active.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExclusiveCapabilities {
    pub platform: &'static str,
    pub os_name: &'static str,
    pub backend: &'static str,
    pub backend_label: &'static str,
    pub decoder_label: &'static str,
    pub supported: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExclusiveOutputDevice {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub enumerator: String,
    pub is_default: bool,
    pub is_external: bool,
    pub is_bluetooth: bool,
    pub default_sample_rate_hz: u32,
    pub default_channels: u16,
    pub default_bit_depth: u16,
}

pub fn capabilities() -> ExclusiveCapabilities {
    ExclusiveCapabilities {
        platform: "win32",
        os_name: "Windows",
        backend: "wasapi",
        backend_label: "WASAPI (Shared active; Exclusive render port pending)",
        decoder_label: "WebView2 / Pending Native Rust WASAPI Renderer",
        supported: false,
        reason: "Real MMDevice enumeration is active; Bit-Perfect Exclusive PCM output engine from desktop/native/wasapi_exclusive.cpp has not yet been ported to Rust."
            .into(),
    }
}

pub fn empty_state() -> serde_json::Value {
    serde_json::json!({
        "active": false,
        "paused": false,
        "ended": false,
        "deviceLost": false,
        "clockFlowing": false,
        "deviceId": "",
        "deviceName": "",
        "currentTimeSec": 0.0,
        "durationSec": 0.0,
        "sourceSampleRateHz": 0,
        "sourceBitDepth": 0,
        "sourceChannels": 0,
        "outputSampleRateHz": 0,
        "outputBitDepth": 0,
        "outputContainerBits": 0,
        "bufferFrames": 0,
        "latencyMs": 0.0,
        "error": ""
    })
}

/// Enumerates real active Windows audio playback endpoints via Win32 MMDevice API.
#[cfg(windows)]
pub fn list_render_devices() -> Vec<ExclusiveOutputDevice> {
    use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE,
    };
    use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED, STGM_READ,
    };

    let mut out = Vec::new();
    unsafe {
        let co_hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = co_hr.is_ok();

        let enumerator: Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL);
        if let Ok(en) = enumerator {
            let default_id = en
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .ok()
                .and_then(|d| {
                    d.GetId().ok().map(|p| {
                        let s = p.to_string().unwrap_or_default();
                        CoTaskMemFree(Some(p.0 as _));
                        s
                    })
                })
                .unwrap_or_default();

            if let Ok(coll) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
                let count = coll.GetCount().unwrap_or(0);
                for i in 0..count {
                    let Ok(dev) = coll.Item(i) else {
                        continue;
                    };
                    let id = dev
                        .GetId()
                        .ok()
                        .map(|p| {
                            let s = p.to_string().unwrap_or_default();
                            CoTaskMemFree(Some(p.0 as _));
                            s
                        })
                        .unwrap_or_default();
                    let name = dev
                        .OpenPropertyStore(STGM_READ)
                        .ok()
                        .and_then(|store| store.GetValue(&PKEY_Device_FriendlyName).ok())
                        .and_then(|pv| {
                            let s = PropVariantToStringAlloc(&pv)
                                .ok()
                                .map(|pw| {
                                    let val = pw.to_string().unwrap_or_default();
                                    CoTaskMemFree(Some(pw.0 as _));
                                    val
                                });
                            s
                        })
                        .unwrap_or_else(|| "Windows Audio Output".into());

                    let lower = name.to_ascii_lowercase();
                    let is_bluetooth =
                        lower.contains("bluetooth") || lower.contains("hands-free ag");
                    let is_external = lower.contains("usb")
                        || lower.contains("dac")
                        || lower.contains("hdmi")
                        || lower.contains("displayport");
                    let is_default = !default_id.is_empty() && id == default_id;

                    out.push(ExclusiveOutputDevice {
                        id,
                        name,
                        kind: "render".into(),
                        enumerator: if is_bluetooth { "BTH" } else { "HDAUDIO" }.into(),
                        is_default,
                        is_external,
                        is_bluetooth,
                        default_sample_rate_hz: 48_000,
                        default_channels: 2,
                        default_bit_depth: 16,
                    });
                }
            }
        }

        if should_uninit {
            CoUninitialize();
        }
    }
    out
}

#[cfg(not(windows))]
pub fn list_render_devices() -> Vec<ExclusiveOutputDevice> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capabilities_are_honest() {
        let cap = capabilities();
        assert_eq!(cap.platform, "win32");
        assert!(!cap.supported);
        assert!(cap.reason.contains("not yet been ported"));
    }

    #[cfg(windows)]
    #[test]
    fn mmdevice_enumeration_does_not_panic() {
        let devs = list_render_devices();
        println!("Enumerated {} active Windows render endpoint(s):", devs.len());
        for d in &devs {
            println!("  - {} (default={}, bt={})", d.name, d.is_default, d.is_bluetooth);
        }
    }
}
