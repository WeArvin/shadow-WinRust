use super::*;

const EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const BALANCED: GUID = GUID::from_u128(0);

/// An export of powrprof.dll that its import library does not list, so it is looked up at run time.
fn powrprof(name: &[u8]) -> Option<usize> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let dll: Vec<u16> = "powrprof.dll".encode_utf16().chain([0]).collect();
    unsafe { GetProcAddress(LoadLibraryW(dll.as_ptr()), name.as_ptr()).map(|f| f as usize) }
}

/// The power mode in force (None where Windows has no such setting).
fn overlay() -> Option<GUID> {
    let f = powrprof(b"PowerGetActualOverlayScheme\0")?;
    let mut g = BALANCED;
    (unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(*mut GUID) -> u32>(f)(&mut g) } == 0).then_some(g)
}

/// On while the power mode is "best power efficiency" or Windows' battery saver is on.
pub fn energy_saver() -> bool {
    let eco = overlay().is_some_and(|g| same_guid(&g, &EFFICIENCY));
    let mut s: SYSTEM_POWER_STATUS = unsafe { std::mem::zeroed() };
    eco || (unsafe { GetSystemPowerStatus(&mut s) } != 0 && s.SystemStatusFlag == 1)
}

fn set_overlay(g: GUID) -> bool {
    match powrprof(b"PowerSetActiveOverlayScheme\0") {
        Some(f) => (unsafe { std::mem::transmute::<usize, unsafe extern "system" fn(GUID) -> u32>(f)(g) }) == 0,
        None => false,
    }
}

fn same_guid(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

fn guid_text(g: &GUID) -> String {
    let d = g.data4;
    format!("{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}", g.data1, g.data2, g.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7])
}

fn parse_guid(text: &str) -> Option<GUID> {
    let hex: String = text.trim().chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some(GUID::from_u128(u128::from_str_radix(&hex, 16).ok()?))
}

/// The overlay in force before Energy Saver was switched on here, kept on disk so a bar restart
/// (or crash) between on and off still restores it — e.g. Best Performance — instead of Balanced.
fn prior_overlay_file() -> std::path::PathBuf {
    crate::appdata_file("topbar-energy-saver-prior.txt")
}

fn saved_prior_overlay() -> Option<GUID> {
    parse_guid(&std::fs::read_to_string(prior_overlay_file()).ok()?)
}

pub fn set_energy_saver(on: bool) {
    if on {
        // Save the prior overlay before changing it, unless efficiency is already in force (set
        // by Windows or an earlier switch-on): then the saved prior, if any, is the original one.
        if let Some(cur) = overlay() {
            if !same_guid(&cur, &EFFICIENCY) {
                let _ = std::fs::write(prior_overlay_file(), guid_text(&cur));
            }
        }
        set_overlay(EFFICIENCY);
    } else {
        // Restore the saved prior overlay. Balanced (the zero overlay) is only the fallback when
        // nothing was saved — efficiency was switched on outside the bar, so there is no prior
        // state of ours to put back.
        let target = saved_prior_overlay().unwrap_or(BALANCED);
        if set_overlay(target) {
            let _ = std::fs::remove_file(prior_overlay_file());
        }
    }
}

// ---- accessibility ----

const SKF_ON: u32 = 1; // STICKYKEYS / FILTERKEYS: the feature is on

pub fn sticky_keys() -> bool {
    let mut k = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
    unsafe { SystemParametersInfoW(SPI_GETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, 0) != 0 && k.dwFlags & SKF_ON != 0 }
}

pub fn filter_keys() -> bool {
    let mut k = FILTERKEYS { cbSize: size_of::<FILTERKEYS>() as u32, dwFlags: 0, iWaitMSec: 0, iDelayMSec: 0, iRepeatMSec: 0, iBounceMSec: 0 };
    unsafe { SystemParametersInfoW(SPI_GETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, 0) != 0 && k.dwFlags & SKF_ON != 0 }
}

/// Switches sticky keys (`filter` false) or filter keys; the setting is kept for the user.
pub fn set_keys(filter: bool, on: bool) {
    unsafe {
        if filter {
            let mut k = FILTERKEYS { cbSize: size_of::<FILTERKEYS>() as u32, dwFlags: 0, iWaitMSec: 0, iDelayMSec: 0, iRepeatMSec: 0, iBounceMSec: 0 };
            SystemParametersInfoW(SPI_GETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, 0);
            k.dwFlags = if on { k.dwFlags | SKF_ON } else { k.dwFlags & !SKF_ON };
            SystemParametersInfoW(SPI_SETFILTERKEYS, k.cbSize, &mut k as *mut _ as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
        } else {
            let mut k = STICKYKEYS { cbSize: size_of::<STICKYKEYS>() as u32, dwFlags: 0 };
            SystemParametersInfoW(SPI_GETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, 0);
            k.dwFlags = if on { k.dwFlags | SKF_ON } else { k.dwFlags & !SKF_ON };
            SystemParametersInfoW(SPI_SETSTICKYKEYS, k.cbSize, &mut k as *mut _ as _, SPIF_UPDATEINIFILE | SPIF_SENDCHANGE);
        }
    }
}

/// Whether a program of that exe name is running (Narrator.exe, Magnify.exe).
pub fn running(exe: &str) -> bool {
    use windows_sys::Win32::{Foundation::CloseHandle, System::Diagnostics::ToolHelp::*};
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        let mut ok = Process32FirstW(snap, &mut e) != 0;
        while ok && !found {
            let n = &e.szExeFile[..e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len())];
            found = String::from_utf16_lossy(n).eq_ignore_ascii_case(exe);
            ok = Process32NextW(snap, &mut e) != 0;
        }
        CloseHandle(snap);
        found
    }
}

/// Anything of the accessibility group is on (lights the tile).
pub fn accessibility_on() -> bool {
    sticky_keys() || filter_keys() || running("Narrator.exe") || running("Magnify.exe")
}

// ---- mobile hotspot (#176) ----

// -1: no internet connection to share (or no hotspot), 0 off, 1 on, -2 not read yet
pub(super) static HOT: AtomicI8 = AtomicI8::new(-2);

fn tethering() -> Option<windows::Networking::NetworkOperators::NetworkOperatorTetheringManager> {
    use windows::Networking::{Connectivity::NetworkInformation, NetworkOperators::NetworkOperatorTetheringManager};
    unsafe { let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED); }
    let p = NetworkInformation::GetInternetConnectionProfile().ok()?;
    NetworkOperatorTetheringManager::CreateFromConnectionProfile(&p).ok()
}

pub(super) fn read_hotspot() {
    use windows::Networking::NetworkOperators::TetheringOperationalState;
    let s = tethering().and_then(|m| m.TetheringOperationalState().ok());
    HOT.store(match s { Some(TetheringOperationalState::On | TetheringOperationalState::InTransition) => 1, Some(TetheringOperationalState::Off) => 0, _ => -1 }, Relaxed);
}

pub fn hotspot() -> Option<bool> {
    match HOT.load(Relaxed) {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

/// Starts or stops sharing the internet connection over Wi-Fi (the network name and password are the ones set in Windows).
pub fn set_hotspot(on: bool) {
    HOT.store(on as i8, Relaxed);
    std::thread::spawn(move || {
        if let Some(m) = tethering() {
            let _ = if on { m.StartTetheringAsync().and_then(|a| a.join()).map(|_| ()) } else { m.StopTetheringAsync().and_then(|a| a.join()).map(|_| ()) };
        }
        read_hotspot();
    });
}

// ---- night light (#166) ----
// Windows keeps it in a CloudStore blob; byte 18 is 0x15 when on, 0x13 when off, and "on" carries two more bytes (10 00) at 23.
// shortcut: the blob layout is undocumented (the same as the community toggles use); if Windows changes it the tile shows None.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_guid_text_round_trips() {
        for g in [EFFICIENCY, BALANCED, GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238)] {
            assert_eq!(parse_guid(&guid_text(&g)).map(|p| guid_text(&p)), Some(guid_text(&g)));
        }
        assert_eq!(guid_text(&EFFICIENCY), "961cc777-2547-4f9d-8174-7d86181b8a7a");
        assert_eq!(guid_text(&BALANCED), "00000000-0000-0000-0000-000000000000");
        assert!(parse_guid("not a guid").is_none());
        assert!(parse_guid("961cc777-2547-4f9d-8174-7d86181b8a7").is_none(), "short");
        assert!(parse_guid("").is_none());
    }
}
