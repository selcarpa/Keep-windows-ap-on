use log;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::*;

const DIGCF_PRESENT: u32 = 0x00000002;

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

unsafe fn get_device_desc(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u8; 512];
    let mut data_type = 0u32;

    let ok = SetupDiGetDeviceRegistryPropertyW(
        set,
        data,
        SPDRP_DEVICEDESC,
        Some(&mut data_type as *mut u32),
        Some(&mut buf),
        Some(std::ptr::null_mut()),
    );

    if ok.is_ok() {
        let len = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        let bytes = &buf[..len];
        let chars: Vec<u16> = bytes
            .chunks(2)
            .filter_map(|c| {
                if c.len() == 2 {
                    Some(u16::from_le_bytes([c[0], c[1]]))
                } else {
                    None
                }
            })
            .collect();
        if !chars.is_empty() {
            return Some(String::from_utf16_lossy(&chars));
        }
    }
    None
}

unsafe fn get_instance_id(set: HDEVINFO, data: &SP_DEVINFO_DATA) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut required = 0u32;

    let ok =
        SetupDiGetDeviceInstanceIdW(set, data, Some(&mut buf), Some(&mut required as *mut u32));

    if ok.is_ok() && required > 0 {
        let len = (required as usize - 1).min(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    } else {
        None
    }
}

pub fn find_and_log_adapters() -> Vec<AdapterInfo> {
    let adapters = find_all();
    if adapters.is_empty() {
        log::info!("未找到 Wi-Fi Direct 虚拟网卡");
    } else {
        log::info!("找到 {} 个 Wi-Fi Direct 虚拟网卡:", adapters.len());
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
            SETUP_DI_GET_CLASS_DEVS_FLAGS(DIGCF_PRESENT),
        )
    };

    let set = match set_result {
        Ok(s) => s,
        Err(_) => {
            log::error!("SetupDiGetClassDevsW 失败");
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
                if desc.contains("Wi-Fi Direct") && desc.contains("Virtual") {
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

pub fn uninstall_adapters(adapters: &[AdapterInfo]) {
    if adapters.is_empty() {
        log::info!("没有需要卸载的虚拟网卡");
        return;
    }

    log::info!("开始卸载 {} 个虚拟网卡...", adapters.len());

    for a in adapters {
        log::info!("正在卸载: {} ...", a.description);

        unsafe {
            let mut dev_inst: u32 = 0;
            let wide: Vec<u16> = a
                .instance_id
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();

            let cr = CM_Locate_DevNodeW(
                &mut dev_inst,
                PCWSTR::from_raw(wide.as_ptr()),
                CM_LOCATE_DEVNODE_FLAGS(0),
            );

            if cr == CR_SUCCESS {
                let cr2 = CM_Uninstall_DevNode(dev_inst, 0);
                if cr2 == CR_SUCCESS {
                    log::info!("  -> 成功");
                } else {
                    log::warn!("  -> CM_Uninstall_DevNode 失败 (code={})", cr2.0);
                }
            } else {
                log::warn!("  -> CM_Locate_DevNodeW 失败 (code={})", cr.0);
            }
        }
    }
}
