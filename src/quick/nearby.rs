//! Finding each other: Windows' own mDNS, and the Bluetooth signal that makes Android phones show themselves.
use super::{name, Emit};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::json;
use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Mutex;
use windows::core::{w, Ref, HSTRING, PCWSTR, PWSTR};
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementDataSection, BluetoothLEAdvertisementPublisher, BluetoothLEAdvertisementPublisherStatus,
    BluetoothLEAdvertisementPublisherStatusChangedEventArgs,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataWriter;
use windows::Win32::NetworkManagement::Dns::*;

const SERVICE: &str = "_FC9F5ED42C8A._tcp.local";
const VERSION: u32 = DNS_QUERY_REQUEST_VERSION1.0 as u32;
const PENDING: i32 = 9506; // DNS_REQUEST_PENDING
const MAX_PEERS: usize = 64;

struct Nearby {
    emit: Emit,
    own: String,
    peers: HashMap<String, SocketAddr>,
    browse: DNS_SERVICE_CANCEL,
    instance: *mut DNS_SERVICE_INSTANCE,
    beacon: Option<BluetoothLEAdvertisementPublisher>,
}
// The pointers are only handed back to Windows, under the lock.
unsafe impl Send for Nearby {}

/// Windows calls back on its own threads, also late, so the callbacks look here instead of holding a pointer.
static NOW: Mutex<Option<Nearby>> = Mutex::new(None);
/// Names Windows may still be resolving. Kept, because it does not say when it is done with them.
static NAMES: Mutex<Option<HashMap<String, HSTRING>>> = Mutex::new(None);

fn failed(what: &str, code: i32) -> io::Error {
    io::Error::other(format!("{what} ({code})"))
}

pub fn start(own: &str, info: &str, port: u16, emit: Emit) -> io::Result<()> {
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "RustDrop".into());
    let (full, host) = (HSTRING::from(format!("{own}.{SERVICE}")), HSTRING::from(format!("{host}.local")));
    let value = HSTRING::from(info);
    let (keys, values) = ([w!("n")], [PCWSTR(value.as_ptr())]);
    unsafe {
        let instance =
            DnsServiceConstructInstance(&full, &host, None, None, port, 0, 0, 1, keys.as_ptr(), values.as_ptr());
        if instance.is_null() {
            return Err(io::Error::last_os_error());
        }
        let now = Nearby {
            emit,
            own: own.into(),
            peers: HashMap::new(),
            browse: Default::default(),
            instance,
            beacon: None,
        };
        *NOW.lock().unwrap() = Some(now);
        let code = DnsServiceRegister(&registration(instance), None) as i32;
        if code != PENDING {
            NOW.lock().unwrap().take();
            return Err(failed("Windows couldn't announce this PC", code));
        }
        let query = HSTRING::from(SERVICE);
        let request = DNS_SERVICE_BROWSE_REQUEST {
            Version: VERSION,
            InterfaceIndex: 0,
            QueryName: PCWSTR(query.as_ptr()),
            Anonymous: DNS_SERVICE_BROWSE_REQUEST_0 { pBrowseCallback: Some(browsed) },
            pQueryContext: std::ptr::null_mut(),
        };
        let mut browse = DNS_SERVICE_CANCEL::default();
        let code = DnsServiceBrowse(&request, &mut browse);
        if code != PENDING {
            stop();
            return Err(failed("Windows couldn't look for phones", code));
        }
        if let Some(n) = NOW.lock().unwrap().as_mut() {
            n.browse = browse;
        }
    }
    Ok(())
}

fn registration(instance: *mut DNS_SERVICE_INSTANCE) -> DNS_SERVICE_REGISTER_REQUEST {
    DNS_SERVICE_REGISTER_REQUEST {
        Version: VERSION,
        pServiceInstance: instance,
        pRegisterCompletionCallback: Some(registered),
        ..Default::default()
    }
}

unsafe extern "system" fn registered(_: u32, _: *const c_void, instance: *const DNS_SERVICE_INSTANCE) {
    if !instance.is_null() {
        unsafe { DnsServiceFreeInstance(instance) };
    }
}

unsafe extern "system" fn browsed(_: u32, _: *const c_void, records: *const DNS_RECORDW) {
    let mut r = records;
    while let Some(record) = unsafe { r.as_ref() } {
        if record.wType == DNS_TYPE_PTR.0 as u16
            && let Ok(full) = unsafe { record.Data.PTR.pNameHost.to_string() }
            && let Some((id, _)) = full.split_once('.')
        {
            if record.dwTtl == 0 { forget(&format!("q:{id}")) } else { resolve(id, &full) }
        }
        r = record.pNext;
    }
    if !records.is_null() {
        unsafe { DnsFree(Some(records as _), DnsFreeRecordList) };
    }
}

fn resolve(id: &str, full: &str) {
    match NOW.lock().unwrap().as_ref() {
        Some(n) if n.own != id && !n.peers.contains_key(&format!("q:{id}")) => {}
        _ => return,
    }
    let mut names = NAMES.lock().unwrap();
    let names = names.get_or_insert_default();
    if names.len() >= MAX_PEERS * 16 && !names.contains_key(full) {
        return; // someone is flooding this network
    }
    let name = names.entry(full.into()).or_insert_with(|| HSTRING::from(full));
    let request = DNS_SERVICE_RESOLVE_REQUEST {
        Version: VERSION,
        InterfaceIndex: 0,
        QueryName: PWSTR(name.as_ptr() as _),
        pResolveCompletionCallback: Some(resolved),
        pQueryContext: std::ptr::null_mut(),
    };
    let mut cancel = DNS_SERVICE_CANCEL::default();
    unsafe { DnsServiceResolve(&request, &mut cancel) };
}

unsafe extern "system" fn resolved(_: u32, _: *const c_void, instance: *const DNS_SERVICE_INSTANCE) {
    let Some(i) = (unsafe { instance.as_ref() }) else { return };
    let found = unsafe { read(i) };
    unsafe { DnsServiceFreeInstance(instance) };
    let (Some((id, address, name)), Ok(mut now)) = (found, NOW.lock()) else { return };
    let Some(n) = now.as_mut().filter(|n| n.own != id && n.peers.len() < MAX_PEERS) else { return };
    let id = format!("q:{id}");
    if n.peers.insert(id.clone(), address) != Some(address) {
        (n.emit)(json!({"event": "peer", "id": id, "name": name}));
    }
}

unsafe fn read(i: &DNS_SERVICE_INSTANCE) -> Option<(String, SocketAddr, String)> {
    unsafe {
        let full = i.pszInstanceName.to_string().ok()?;
        let v4 = i.ip4Address.as_ref().map(|a| IpAddr::V4(Ipv4Addr::from(a.to_ne_bytes())));
        let v6 = || i.ip6Address.as_ref().map(|a| IpAddr::V6(Ipv6Addr::from(a.IP6Byte)));
        let ip = v4.or_else(v6)?;
        let info = (0..i.dwPropertyCount as usize)
            .find(|k| (*i.keys.add(*k)).to_string().is_ok_and(|k| k == "n"))
            .and_then(|k| (*i.values.add(k)).to_string().ok())?;
        let info = URL_SAFE_NO_PAD.decode(info.trim_end_matches('=')).ok()?;
        Some((full.split_once('.')?.0.into(), SocketAddr::new(ip, i.wPort), name(&info)?))
    }
}

pub fn address(peer: &str) -> Option<SocketAddr> {
    NOW.lock().unwrap().as_ref()?.peers.get(peer).copied()
}

pub fn forget(peer: &str) {
    if let Some(n) = NOW.lock().unwrap().as_mut()
        && n.peers.remove(peer).is_some()
    {
        (n.emit)(json!({"event": "peer_gone", "id": peer}));
    }
}

/// Android phones announce themselves only while they hear this.
fn publisher(emit: Emit) -> windows::core::Result<BluetoothLEAdvertisementPublisher> {
    let data = DataWriter::new()?;
    data.WriteBytes(&[0x2C, 0xFE, 0xFC, 0x12, 0x8E, 0x01, 0x42, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
    data.WriteBytes(&super::random::<10>())?;
    let publisher = BluetoothLEAdvertisementPublisher::new()?;
    let section = BluetoothLEAdvertisementDataSection::Create(0x16, &data.DetachBuffer()?)?;
    publisher.Advertisement()?.DataSections()?.Append(&section)?;
    // With Bluetooth off, starting works and then stops by itself.
    publisher.StatusChanged(&TypedEventHandler::new(move |_, e: Ref<BluetoothLEAdvertisementPublisherStatusChangedEventArgs>| {
        if e.ok()?.Status()? == BluetoothLEAdvertisementPublisherStatus::Aborted {
            emit(json!({"event": "quiet", "id": "q:"}));
        }
        Ok(())
    }))?;
    publisher.Start()?;
    Ok(publisher)
}

pub fn beacon(on: bool) {
    let mut now = NOW.lock().unwrap();
    let Some(n) = now.as_mut() else { return };
    if on == n.beacon.is_some() {
        return;
    }
    if let Some(b) = n.beacon.take() {
        let _ = b.Stop();
    } else {
        match publisher(n.emit.clone()) {
            Ok(b) => n.beacon = Some(b),
            Err(_) => (n.emit)(json!({"event": "quiet", "id": "q:"})),
        }
    }
}

pub fn stop() {
    beacon(false);
    let Some(n) = NOW.lock().unwrap().take() else { return };
    unsafe {
        if !n.browse.reserved.is_null() {
            DnsServiceBrowseCancel(&n.browse);
        }
        // The instance stays allocated: Windows still reads it while it says goodbye on the network.
        DnsServiceDeRegister(&registration(n.instance), None);
    }
}

#[cfg(test)]
pub fn state() -> Option<i32> {
    Some(NOW.lock().unwrap().as_ref()?.beacon.as_ref()?.Status().ok()?.0)
}
