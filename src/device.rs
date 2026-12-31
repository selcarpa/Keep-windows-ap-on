use log;
use std::process::Command;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

const DIGCF_PRESENT: u32 = 0x00000002;
const DIGCF_ALLCLASSES: u32 = 0x00000004;
const FLAGS_PRESENT_AND_ALL: u32 = DIGCF_PRESENT | DIGCF_ALLCLASSES;

const CM_REMOVE_UI_NOT_OK: u32 = 1;

const GUID_DEVCLASS_NET: GUID = GUID {
    data1: 0x4d36e972,
    data2: 0xe325,
    data3: 0x11ce,
    data4: [0xbf, 0xc1, 0x08, 0x00, 0x2b, 0xe1, 0x03, 0x18],
};

#[derive(Debug)]
pub struct AdapterInfo {
    pub instance_id: String,
    pub description: String,
}

unsafe fn utf16le_from_buf(buf: &[u8]) -> String {
    let pairs = buf.chunks_exact(2);
    let chars: Vec<u16> = pairs.map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&chars)
        .trim_end_matches('\0')
        .to_string()
}

unsafe fn get_device_desc(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u8; 1024];
    let mut data_type = 0u32;

    let ok = SetupDiGetDeviceRegistryPropertyW(
        set,
        data,
        SPDRP_DEVICEDESC,
        Some(&mut data_type as *mut u32),
        Some(&mut buf[..]),
        None,
    );

    if ok.is_ok() {
        let s = utf16le_from_buf(&buf);
        if !s.is_empty() {
            return Some(s);
        }
    }
    None
}

unsafe fn get_instance_id(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u16; 1024];

    let ok = SetupDiGetDeviceInstanceIdW(set, data, Some(&mut buf[..]), None);

    if ok.is_ok() {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if len > 0 {
            return Some(String::from_utf16_lossy(&buf[..len]));
        }
    }
    None
}

fn is_wifi_direct_virtual(desc: &str) -> bool {
    desc.to_lowercase().contains("wi-fi direct") && desc.to_lowercase().contains("virtual")
}

pub fn find_and_log_adapters() -> Vec<AdapterInfo> {
    let adapters = find_all();
    if adapters.is_empty() {
        log::warn!(
            "{}",
            crate::i18n::s(
                "未找到 Wi-Fi Direct 虚拟网卡",
                "No Wi-Fi Direct virtual adapter found"
            )
        );
    } else {
        log::info!(
            "{}",
            crate::tr_fmt!(
                "找到 {} 个 Wi-Fi Direct 虚拟网卡:",
                "Found {} Wi-Fi Direct virtual adapter(s):",
                adapters.len()
            )
        );
        for a in &adapters {
            log::info!("  * {} [{}]", a.description, a.instance_id);
        }
    }
    adapters
}

fn find_all() -> Vec<AdapterInfo> {
    let mut adapters = Vec::new();

    let set_result = unsafe {
        SetupDiGetClassDevsW(
            Some(&GUID_DEVCLASS_NET as *const GUID),
            PCWSTR::null(),
            None,
            SETUP_DI_GET_CLASS_DEVS_FLAGS(FLAGS_PRESENT_AND_ALL),
        )
    };

    let set = match set_result {
        Ok(s) => s,
        Err(_) => {
            log::error!(
                "{}",
                crate::i18n::s("SetupDiGetClassDevsW 失败", "SetupDiGetClassDevsW failed")
            );
            return adapters;
        }
    };

    unsafe {
        let mut info = std::mem::MaybeUninit::<SP_DEVINFO_DATA>::zeroed().assume_init();
        info.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;

        let mut index = 0u32;
        loop {
            let ok = SetupDiEnumDeviceInfo(set, index, &mut info);
            if ok.is_err() {
                break;
            }

            if let Some(desc) = get_device_desc(set, &info) {
                if is_wifi_direct_virtual(&desc) {
                    if let Some(id) = get_instance_id(set, &info) {
                        adapters.push(AdapterInfo {
                            instance_id: id,
                            description: desc,
                        });
                    }
                }
            }

            index += 1;
        }

        _ = SetupDiDestroyDeviceInfoList(set);
    }

    adapters
}

unsafe fn remove_one(instance_id: &str) -> bool {
    let mut dev_inst: u32 = 0;
    let wide: Vec<u16> = instance_id
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let cr = CM_Locate_DevNodeW(
        &mut dev_inst,
        PCWSTR::from_raw(wide.as_ptr()),
        CM_LOCATE_DEVNODE_FLAGS(0),
    );

    if cr != CR_SUCCESS {
        log::warn!(
            "{}",
            crate::tr_fmt!(
                "  -> CM_Locate_DevNodeW 失败 (code={})",
                "  -> CM_Locate_DevNodeW failed (code={})",
                cr.0
            )
        );
        return false;
    }

    let _ = CM_Disable_DevNode(dev_inst, 0);
    let _ = CM_Disable_DevNode(dev_inst, CM_REMOVE_UI_NOT_OK);

    let mut veto_type: PNP_VETO_TYPE = PNP_VETO_TYPE(0);
    let mut veto_buf = [0u16; 512];

    let cr = CM_Query_And_Remove_SubTreeW(
        dev_inst,
        Some(&mut veto_type),
        Some(&mut veto_buf[..]),
        CM_REMOVE_UI_NOT_OK,
    );

    if cr == CR_SUCCESS {
        log::info!("{}", crate::i18n::s("  -> 成功", "  -> OK"));
        true
    } else {
        log::warn!(
            "{}",
            crate::tr_fmt!(
                "  -> CM_Query_And_Remove_SubTreeW 失败 (code={}, veto_type={})",
                "  -> CM_Query_And_Remove_SubTreeW failed (code={}, veto_type={})",
                cr.0,
                veto_type.0
            )
        );
        false
    }
}

pub fn uninstall_adapters(adapters: &[AdapterInfo]) {
    if adapters.is_empty() {
        log::info!(
            "{}",
            crate::i18n::s("没有需要卸载的虚拟网卡", "No virtual adapters to remove")
        );
        return;
    }

    log::info!(
        "{}",
        crate::tr_fmt!(
            "开始卸载 {} 个虚拟网卡...",
            "Removing {} virtual adapter(s)...",
            adapters.len()
        )
    );

    for a in adapters {
        log::info!(
            "{}",
            crate::tr_fmt!(
                "正在卸载: {} ...",
                "Removing: {} ...",
                a.description
            )
        );
        unsafe {
            remove_one(&a.instance_id);
        }
    }
}

pub fn rescan_hardware() {
    log::info!(
        "{}",
        crate::i18n::s("正在扫描硬件改动...", "Scanning for hardware changes...")
    );

    let output = Command::new("pnputil")
        .args(["/scan-devices"])
        .output();

    match output {
        Ok(out) => {
            if out.status.success() {
                log::info!(
                    "{}",
                    crate::i18n::s("硬件扫描成功", "Hardware scan succeeded")
                );
            } else {
                log::warn!(
                    "{}",
                    crate::tr_fmt!("pnputil 返回: {}", "pnputil returned: {}", out.status)
                );
            }
        }
        Err(e) => {
            log::warn!(
                "{}",
                crate::tr_fmt!("pnputil 执行失败: {}", "pnputil failed: {}", e)
            );
        }
    }
}
