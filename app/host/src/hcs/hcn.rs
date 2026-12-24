//! The Host Compute Network's calls as net.rs needs them: networks and ports by id, documents as JSON, and each open
//! handle closed once. Through platform.rs, so the tests' platform answers them too.

use serde_json::Value;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::E_HANDLE;

use super::platform::{
    HcnCloseEndpoint, HcnCloseNetwork, HcnCreateEndpoint, HcnCreateNetwork, HcnDeleteEndpoint, HcnDeleteNetwork, HcnEnumerateEndpoints, HcnEnumerateNetworks,
    HcnOpenEndpoint, HcnOpenNetwork, HcnQueryEndpointProperties, HcnQueryNetworkProperties,
};
use crate::win::{wide, LocalText};

type Raw = *mut core::ffi::c_void;

const PROPERTIES: &str = r#"{"SchemaVersion":{"Major":2,"Minor":0}}"#;

fn check(hr: i32, record: &LocalText, what: &str) -> Result<(), String> {
    let detail = record.text();
    if hr < 0 {
        let msg = serde_json::from_str::<Value>(&detail).ok().and_then(|v| v["Error"].as_str().or(v["ErrorMessage"].as_str()).map(String::from)).unwrap_or(detail);
        return Err(format!("{what}: 0x{:08X} {msg}", hr as u32));
    }
    Ok(())
}

/// The result of a call that opens something: a success that opened nothing is a failure.
fn opened(hr: i32, handle: Raw) -> i32 {
    if hr >= 0 && handle.is_null() { E_HANDLE } else { hr }
}

/// An open network, closed when dropped.
pub struct Network(Raw);

impl Drop for Network {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a network's handle this value owns, closed once.
            unsafe { HcnCloseNetwork(self.0) };
        }
    }
}

/// An open port, closed when dropped.
pub struct Port(Raw);

impl Drop for Port {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: a port's handle this value owns, closed once.
            unsafe { HcnCloseEndpoint(self.0) };
        }
    }
}

// In every error, `what` is what was being done.
impl Network {
    pub fn open(id: &GUID, what: &str) -> Result<Network, String> {
        let mut net = Network(std::ptr::null_mut());
        let mut record = LocalText::default();
        // SAFETY: an id, and pointers of ours for the handle and the record, which `net` and `record` free.
        let hr = unsafe { HcnOpenNetwork(id, &mut net.0, record.out()) };
        check(opened(hr, net.0), &record, what).map(|_| net)
    }

    /// Makes a network, which stays when its handle is closed.
    pub fn create(id: &GUID, document: &Value, what: &str) -> Result<(), String> {
        let document = wide(&document.to_string());
        let mut net = Network(std::ptr::null_mut());
        let mut record = LocalText::default();
        // SAFETY: an id, a NUL-terminated text, and pointers of ours that `net` and `record` free.
        let hr = unsafe { HcnCreateNetwork(id, document.as_ptr(), &mut net.0, record.out()) };
        check(hr, &record, what)
    }

    pub fn delete(id: &GUID, what: &str) -> Result<(), String> {
        let mut record = LocalText::default();
        // SAFETY: an id, and a pointer of ours for the record, which `record` frees.
        let hr = unsafe { HcnDeleteNetwork(id, record.out()) };
        check(hr, &record, what)
    }

    /// Every network of the host; none when they can't be listed.
    pub fn ids() -> Option<Vec<String>> {
        let query = wide("{}");
        let (mut list, mut record) = (LocalText::default(), LocalText::default());
        // SAFETY: a NUL-terminated text, and pointers of ours for the texts, which free themselves.
        let hr = unsafe { HcnEnumerateNetworks(query.as_ptr(), list.out(), record.out()) };
        if hr < 0 { None } else { serde_json::from_str(&list.text()).ok() }
    }

    /// Its properties, as HCN writes them.
    pub fn properties(&self, what: &str) -> Result<String, String> {
        let query = wide(PROPERTIES);
        let (mut found, mut record) = (LocalText::default(), LocalText::default());
        // SAFETY: an open network, a NUL-terminated text, and pointers of ours for the texts, which free themselves.
        let hr = unsafe { HcnQueryNetworkProperties(self.0, query.as_ptr(), found.out(), record.out()) };
        check(hr, &record, what).map(|_| found.text())
    }

    /// Makes a port on it, which stays when its handle is closed.
    pub fn add_port(&self, id: &GUID, document: &Value, what: &str) -> Result<(), String> {
        let document = wide(&document.to_string());
        let mut port = Port(std::ptr::null_mut());
        let mut record = LocalText::default();
        // SAFETY: an open network, an id, a NUL-terminated text, and pointers of ours that `port` and `record` free.
        let hr = unsafe { HcnCreateEndpoint(self.0, id, document.as_ptr(), &mut port.0, record.out()) };
        check(hr, &record, what)
    }
}

impl Port {
    pub fn open(id: &GUID, what: &str) -> Result<Port, String> {
        let mut port = Port(std::ptr::null_mut());
        let mut record = LocalText::default();
        // SAFETY: an id, and pointers of ours for the handle and the record, which `port` and `record` free.
        let hr = unsafe { HcnOpenEndpoint(id, &mut port.0, record.out()) };
        check(opened(hr, port.0), &record, what).map(|_| port)
    }

    pub fn delete(id: &GUID, what: &str) -> Result<(), String> {
        let mut record = LocalText::default();
        // SAFETY: an id, and a pointer of ours for the record, which `record` frees.
        let hr = unsafe { HcnDeleteEndpoint(id, record.out()) };
        check(hr, &record, what)
    }

    /// Every port of the host's networks; none when they can't be listed.
    pub fn ids() -> Option<Vec<String>> {
        let query = wide("{}");
        let (mut list, mut record) = (LocalText::default(), LocalText::default());
        // SAFETY: a NUL-terminated text, and pointers of ours for the texts, which free themselves.
        let hr = unsafe { HcnEnumerateEndpoints(query.as_ptr(), list.out(), record.out()) };
        if hr < 0 { None } else { serde_json::from_str(&list.text()).ok() }
    }

    /// Its properties, as HCN writes them.
    pub fn properties(&self, what: &str) -> Result<String, String> {
        let query = wide(PROPERTIES);
        let (mut found, mut record) = (LocalText::default(), LocalText::default());
        // SAFETY: an open port, a NUL-terminated text, and pointers of ours for the texts, which free themselves.
        let hr = unsafe { HcnQueryEndpointProperties(self.0, query.as_ptr(), found.out(), record.out()) };
        check(hr, &record, what).map(|_| found.text())
    }
}

#[cfg(all(test, feature = "fake-platform"))]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn networks_and_ports_are_made_read_and_deleted_by_id() {
        let (net, port) = (GUID::from_u128(0x1001), GUID::from_u128(0x1002));
        let missing = Network::open(&net, "open it").err().unwrap();
        assert!(missing.starts_with("open it: 0x"), "{missing}");
        let document = json!({ "Name": "lab", "Type": "Internal", "Ipams": [{ "Subnets": [{ "IpAddressPrefix": "10.200.1.0/24" }] }] });
        Network::create(&net, &document, "create it").unwrap();
        let open = Network::open(&net, "open it").unwrap();
        assert!(open.properties("read it").unwrap().contains("10.200.1.0/24"));
        open.add_port(&port, &json!({ "HostComputeNetwork": crate::hcs::net::guid_string(&net), "MacAddress": "00-15-5D-00-00-01" }), "add a port").unwrap();
        assert!(Port::open(&port, "open the port").unwrap().properties("read the port").unwrap().contains("00-15-5D-00-00-01"));
        assert!(Network::ids().unwrap().len() == 1 && Port::ids().unwrap().len() == 1);
        Port::delete(&port, "delete the port").unwrap();
        assert!(Port::open(&port, "open the port").is_err() && Port::ids().unwrap().is_empty());
        drop(open);
        Network::delete(&net, "delete it").unwrap();
        assert!(Network::delete(&net, "delete it").unwrap_err().starts_with("delete it: 0x"));
    }

    #[test]
    fn a_success_without_a_handle_is_a_failure() {
        let mut something = 0u8;
        let handle: Raw = (&raw mut something).cast();
        assert_eq!((opened(0, handle), opened(0, std::ptr::null_mut()), opened(-5, std::ptr::null_mut())), (0, E_HANDLE, -5));
    }
}
