use std::process::Command;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WiFi::{
    WlanCloseHandle, WlanFreeMemory, WlanHostedNetworkQueryStatus, WlanOpenHandle,
    WLAN_HOSTED_NETWORK_STATUS,
};

pub fn get_client_count_via_wlan_api() -> Option<u32> {
    unsafe {
        let mut handle: HANDLE = HANDLE::default();
        let mut version: u32 = 0;

        if WlanOpenHandle(2, None, &mut version, &mut handle) != 0 {
            return None;
        }

        let mut status: *mut WLAN_HOSTED_NETWORK_STATUS = std::ptr::null_mut();
        if WlanHostedNetworkQueryStatus(handle, &mut status, None) != 0 {
            let _ = WlanCloseHandle(handle, None);
            return None;
        }

        let count = (*status).dwNumberOfPeers;
        WlanFreeMemory(status as *const _);
        let _ = WlanCloseHandle(handle, None);
        Some(count)
    }
}

pub fn get_client_count_via_netsh() -> Option<u32> {
    let output = Command::new("netsh")
        .args(["wlan", "show", "hostednetwork"])
        .output()
        .ok()?;

    let output_str = String::from_utf8_lossy(&output.stdout);

    for line in output_str.lines() {
        let line = line.trim();
        if line.to_lowercase().contains("number of clients") {
            if let Some(count) = line.split(':').nth(1) {
                if let Ok(count) = count.trim().parse::<u32>() {
                    return Some(count);
                }
            }
        }
    }

    let output_str_stderr = String::from_utf8_lossy(&output.stderr);
    for line in output_str_stderr.lines() {
        let line = line.trim();
        if line.to_lowercase().contains("number of clients") {
            if let Some(count) = line.split(':').nth(1) {
                if let Ok(count) = count.trim().parse::<u32>() {
                    return Some(count);
                }
            }
        }
    }

    None
}

pub fn get_actual_client_count() -> Option<u32> {
    get_client_count_via_wlan_api().or_else(get_client_count_via_netsh)
}
