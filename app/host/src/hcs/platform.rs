//! Every call the machines' lifecycle makes into Windows below GpuVM's own logic: the Host Compute Service and
//! Network, the host's network tables, the virtual disk API, the host's firewall (wfp.rs, viewer_net.rs), the
//! adapters' hardening script and the clock. Normal builds re-export the real functions, nothing else; with the
//! `fake-platform` feature (tests only) the same names are an in-memory platform (fake_platform.rs).

#[cfg(not(feature = "fake-platform"))]
pub(crate) use windows_sys::Win32::System::HostComputeSystem::{
    HcsCloseComputeSystem, HcsCloseOperation, HcsCreateComputeSystem, HcsCreateEmptyGuestStateFile, HcsCreateEmptyRuntimeStateFile, HcsCreateOperation,
    HcsEnumerateComputeSystems, HcsGetComputeSystemProperties, HcsGrantVmAccess, HcsModifyComputeSystem, HcsOpenComputeSystem, HcsPauseComputeSystem,
    HcsResumeComputeSystem, HcsRevokeVmAccess, HcsShutDownComputeSystem, HcsStartComputeSystem, HcsTerminateComputeSystem, HcsWaitForOperationResult,
};

#[cfg(not(feature = "fake-platform"))]
pub(crate) use windows_sys::Win32::System::HostComputeNetwork::{
    HcnCloseEndpoint, HcnCloseNetwork, HcnCreateEndpoint, HcnCreateNetwork, HcnDeleteEndpoint, HcnDeleteNetwork, HcnEnumerateEndpoints, HcnEnumerateNetworks,
    HcnOpenEndpoint, HcnOpenNetwork, HcnQueryEndpointProperties, HcnQueryNetworkProperties,
};

#[cfg(not(feature = "fake-platform"))]
pub(crate) use windows_sys::Win32::NetworkManagement::IpHelper::{FlushIpNetTable2, FreeMibTable, GetAdaptersAddresses, GetIpForwardTable2};

#[cfg(not(feature = "fake-platform"))]
pub(crate) use windows_sys::Win32::{Foundation::CloseHandle, Storage::Vhd::{GetVirtualDiskInformation, OpenVirtualDisk}};

#[cfg(not(feature = "fake-platform"))]
pub(crate) use super::{viewer_net::revoke_address, wfp};

#[cfg(not(feature = "fake-platform"))]
pub(crate) use crate::commands::hyperv::windows_powershell;
#[cfg(not(feature = "fake-platform"))]
pub(crate) use crate::core::gpu_share::host_block;
#[cfg(not(feature = "fake-platform"))]
pub(crate) use crate::core::paths::private_temp;

#[cfg(not(feature = "fake-platform"))]
pub(crate) use std::{thread::sleep, time::Instant};

#[cfg(feature = "fake-platform")]
pub(crate) use super::fake_platform::ffi::*;
