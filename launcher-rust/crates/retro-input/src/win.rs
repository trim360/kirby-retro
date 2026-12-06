//! Interrogation de Windows. Aucune écriture : les périphériques HID sont ouverts avec un accès nul (requêtes d'attributs seulement).

use crate::{classify, Battery, Device, Kind, Source, XInputInfo};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::UI::Input::XboxController::*;

const USAGE_PAGE_GENERIC_DESKTOP: u16 = 1;
const USAGE_JOYSTICK: u16 = 4;
const USAGE_GAMEPAD: u16 = 5;

/// Instantané des manettes vues par Windows : XInput d'abord, puis HID.
pub fn snapshot() -> Vec<Device> {
    let mut devices = xinput_devices();
    devices.extend(hid_devices(true));
    devices
}

/// Tous les périphériques HID présents (claviers, souris, etc.), sans filtre : sert à vérifier que l'énumération fonctionne.
pub fn snapshot_hid_unfiltered() -> Vec<Device> {
    hid_devices(false)
}

fn xinput_devices() -> Vec<Device> {
    (0..4u32)
        .filter_map(|slot| {
            let mut caps: XINPUT_CAPABILITIES = unsafe { zeroed() };
            if unsafe { XInputGetCapabilities(slot, 0, &mut caps) } != ERROR_SUCCESS {
                return None;
            }
            let mut battery: XINPUT_BATTERY_INFORMATION = unsafe { zeroed() };
            let battery = (unsafe { XInputGetBatteryInformation(slot, BATTERY_DEVTYPE_GAMEPAD, &mut battery) } == ERROR_SUCCESS).then_some(match battery.BatteryType {
                BATTERY_TYPE_WIRED => Battery::Wired,
                BATTERY_TYPE_DISCONNECTED => Battery::Unknown,
                _ => match battery.BatteryLevel {
                    BATTERY_LEVEL_EMPTY => Battery::Empty,
                    BATTERY_LEVEL_LOW => Battery::Low,
                    BATTERY_LEVEL_MEDIUM => Battery::Medium,
                    BATTERY_LEVEL_FULL => Battery::Full,
                    _ => Battery::Unknown,
                },
            });
            Some(Device {
                source: Source::XInput(slot),
                name: format!("Manette XInput {slot} ({})", xinput_subtype_name(caps.SubType)),
                // XInput ne donne pas les identifiants USB : la classe est Xbox par définition de l'API.
                vendor: crate::VID_MICROSOFT,
                product: 0,
                kind: Kind::Xbox,
                hid_usage: None,
                input_report_len: None,
                xinput: Some(XInputInfo { device_type: caps.Type, sub_type: caps.SubType, wireless: caps.Flags & XINPUT_CAPS_WIRELESS != 0, rumble: caps.Vibration.wLeftMotorSpeed != 0 || caps.Vibration.wRightMotorSpeed != 0, battery }),
                verified: false,
            })
        })
        .collect()
}

fn xinput_subtype_name(sub_type: u8) -> &'static str {
    match sub_type {
        XINPUT_DEVSUBTYPE_GAMEPAD => "manette",
        XINPUT_DEVSUBTYPE_WHEEL => "volant",
        XINPUT_DEVSUBTYPE_ARCADE_STICK => "stick arcade",
        XINPUT_DEVSUBTYPE_FLIGHT_STICK => "manche de vol",
        XINPUT_DEVSUBTYPE_DANCE_PAD => "tapis de danse",
        XINPUT_DEVSUBTYPE_GUITAR => "guitare",
        XINPUT_DEVSUBTYPE_DRUM_KIT => "batterie",
        _ => "type inconnu",
    }
}

fn wide_to_string(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
}

fn hid_devices(only_gamepads: bool) -> Vec<Device> {
    let mut found = Vec::new();
    let mut guid: GUID = unsafe { zeroed() };
    unsafe { HidD_GetHidGuid(&mut guid) };
    let set = unsafe { SetupDiGetClassDevsW(&guid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE) };
    if set as isize == -1 {
        return found;
    }
    let mut index = 0;
    loop {
        let mut data: SP_DEVICE_INTERFACE_DATA = unsafe { zeroed() };
        data.cbSize = size_of::<SP_DEVICE_INTERFACE_DATA>() as u32;
        if unsafe { SetupDiEnumDeviceInterfaces(set, null(), &guid, index, &mut data) } == 0 {
            break;
        }
        index += 1;
        if let Some(path) = interface_path(set, &data) {
            if let Some(device) = hid_device(path, only_gamepads) {
                found.push(device);
            }
        }
    }
    unsafe { SetupDiDestroyDeviceInfoList(set) };
    found
}

fn interface_path(set: HDEVINFO, data: &SP_DEVICE_INTERFACE_DATA) -> Option<String> {
    let mut needed = 0u32;
    unsafe { SetupDiGetDeviceInterfaceDetailW(set, data, null_mut(), 0, &mut needed, null_mut()) };
    if (needed as usize) < size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() {
        return None;
    }
    // Tampon aligné sur 4 octets pour la structure à taille variable.
    let mut buf = vec![0u32; (needed as usize).div_ceil(4)];
    let detail = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
    unsafe { (*detail).cbSize = size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32 };
    if unsafe { SetupDiGetDeviceInterfaceDetailW(set, data, detail, needed, null_mut(), null_mut()) } == 0 {
        return None;
    }
    let chars = (needed as usize - 4) / 2;
    let path = unsafe { std::slice::from_raw_parts(std::ptr::addr_of!((*detail).DevicePath) as *const u16, chars) };
    Some(wide_to_string(path))
}

fn hid_device(path: String, only_gamepads: bool) -> Option<Device> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // Accès nul : suffisant pour HidD_Get*, et on ne perturbe pas le jeu qui utiliserait la manette.
    let handle = unsafe { CreateFileW(wide.as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, 0, null_mut()) };
    if handle == INVALID_HANDLE_VALUE {
        return None;
    }
    let mut attributes: HIDD_ATTRIBUTES = unsafe { zeroed() };
    attributes.Size = size_of::<HIDD_ATTRIBUTES>() as u32;
    let ok = unsafe { HidD_GetAttributes(handle, &mut attributes) };
    let mut name = [0u16; 126];
    let named = unsafe { HidD_GetProductString(handle, name.as_mut_ptr() as *mut _, (name.len() * 2) as u32) };
    let mut usage = None;
    let mut report_len = None;
    let mut preparsed: PHIDP_PREPARSED_DATA = 0;
    if unsafe { HidD_GetPreparsedData(handle, &mut preparsed) } {
        let mut caps: HIDP_CAPS = unsafe { zeroed() };
        if unsafe { HidP_GetCaps(preparsed, &mut caps) } == HIDP_STATUS_SUCCESS {
            usage = Some((caps.UsagePage, caps.Usage));
            report_len = Some(caps.InputReportByteLength);
        }
        unsafe { HidD_FreePreparsedData(preparsed) };
    }
    unsafe { CloseHandle(handle) };
    if !ok {
        return None;
    }
    let kind = classify(attributes.VendorID, attributes.ProductID);
    let gamepad_like = matches!(usage, Some((USAGE_PAGE_GENERIC_DESKTOP, USAGE_JOYSTICK | USAGE_GAMEPAD)));
    // On garde les manettes de jeu, et tout ce que Nintendo expose (une Wiimote n'annonce pas toujours un usage de manette).
    if only_gamepads && !gamepad_like && attributes.VendorID != crate::VID_NINTENDO {
        return None;
    }
    Some(Device {
        source: Source::Hid(path),
        name: if named { wide_to_string(&name) } else { String::new() },
        vendor: attributes.VendorID,
        product: attributes.ProductID,
        kind,
        hid_usage: usage,
        input_report_len: report_len,
        xinput: None,
        verified: false,
    })
}
