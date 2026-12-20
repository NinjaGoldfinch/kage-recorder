//! The machine: its Windows build, its GPUs, the D3D11 device capture and
//! encoding share, and the clock both run on. Ported from
//! `spikes/p0c-video/src/win/video.rs` and `mod.rs`.

use std::sync::OnceLock;

use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_DEVICE_HUNG,
    DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR,
    IDXGIAdapter, IDXGIAdapter1, IDXGIDevice, IDXGIFactory1,
};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
use windows::core::{Interface, w};

use crate::recorder::own::clock::HNS_PER_SECOND;
use crate::recorder::own::select;

/// The Windows build number, e.g. 26200, or `None` if it cannot be read.
///
/// `RtlGetVersion`, because `GetVersionEx` lies to an executable with no
/// compatibility manifest.
pub fn windows_build() -> Option<u32> {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is live with its size field set, which is the whole of
    // RtlGetVersion's contract.
    unsafe { RtlGetVersion(&mut info) }.ok().ok()?;
    Some(info.dwBuildNumber)
}

/// The performance counter in 100 ns units: the timebase WGC's
/// `SystemRelativeTime` and WASAPI's packet positions are reported in, and
/// the one the video tick grid is laid on.
pub fn qpc_hns() -> i64 {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: `f` is a live out-parameter; this cannot fail on XP or later.
        let _ = unsafe { QueryPerformanceFrequency(&mut f) };
        f.max(1)
    });
    let mut count = 0i64;
    // SAFETY: `count` is a live out-parameter.
    let _ = unsafe { QueryPerformanceCounter(&mut count) };
    (i128::from(count) * i128::from(HNS_PER_SECOND) / i128::from(frequency)) as i64
}

/// Whether Media Foundation is installed, asked without calling into it.
///
/// **Checked before the first MF call, every time.** `mfplat.dll` is
/// delay-loaded (`build.rs`), so a Windows N edition without the Media
/// Feature Pack can still start the app and use its library. The price is
/// that calling an MF function there would raise an exception from the
/// delay-load helper instead of returning an error, so nothing may reach one
/// until this has said yes.
///
/// `mfplat.dll` is the only one: every Media Foundation function the own
/// backend calls is in it since #239 retired the sink writer, which was
/// `mfreadwrite.dll`'s. The encoders themselves are COM objects that
/// `mfplat` activates, and a missing one is an error from that call.
pub fn media_foundation() -> Result<(), String> {
    // SAFETY: a static, NUL-terminated name; System32 only, so nothing on the
    // search path can stand in for it. The module stays loaded for the
    // process's life, which is what the delay-load helper would do.
    if let Err(e) = unsafe { LoadLibraryExW(w!("mfplat.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
    {
        return Err(format!(
            "Media Foundation is not installed (mfplat.dll: {e}); a Windows N edition needs the \
             Media Feature Pack"
        ));
    }
    Ok(())
}

// --- Adapters ------------------------------------------------------------

/// One DXGI adapter, the COM object alongside the plain description
/// `select::rank` reads.
pub struct Adapter {
    pub adapter: IDXGIAdapter1,
    pub info: select::Adapter,
    /// `DedicatedVideoMemory`, in bytes: what the slot pool's growth is
    /// capped by (`own::slots`).
    pub dedicated: u64,
}

pub fn adapters() -> Result<Vec<Adapter>, String> {
    // SAFETY: no arguments; the factory is a COM object owned by the result.
    let factory: IDXGIFactory1 =
        unsafe { CreateDXGIFactory1() }.map_err(|e| format!("CreateDXGIFactory1 failed: {e}"))?;
    let mut out = Vec::new();
    for index in 0.. {
        // SAFETY: `factory` is live; an index past the end is
        // DXGI_ERROR_NOT_FOUND, which ends the loop.
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(index) }) else {
            break;
        };
        // SAFETY: `adapter` is live.
        let desc = unsafe { adapter.GetDesc1() }.map_err(|e| format!("GetDesc1 failed: {e}"))?;
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        out.push(Adapter {
            adapter,
            info: select::Adapter {
                name: String::from_utf16_lossy(&desc.Description[..len]),
                vendor: desc.VendorId,
                software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            },
            dedicated: desc.DedicatedVideoMemory as u64,
        });
    }
    Ok(out)
}

// --- The device ----------------------------------------------------------

/// The D3D11 device, its immediate context, and the WinRT wrapper WGC's
/// frame pool takes. One per warm session: the capture copies and the
/// encoder both run on it.
pub struct Device {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub winrt: IDirect3DDevice,
}

/// Why the device has gone, or `None` while it is healthy.
///
/// A driver update, a TDR (the GPU hung and Windows reset it), the GPU being
/// removed, or a laptop switching the adapter it renders on all remove the
/// device: every object made from it stops working for good, and D3D says so
/// as `DXGI_ERROR_DEVICE_REMOVED`, `_RESET` or `_HUNG` from whichever call
/// next checks. The session's loop asks this every pass, so the recording
/// ends with what it has rather than failing one call at a time.
pub fn removed(device: &Device) -> Option<String> {
    // SAFETY: `device` is live; the call only reads its removal state.
    let reason = unsafe { device.device.GetDeviceRemovedReason() }.err()?;
    let name = match reason.code() {
        DXGI_ERROR_DEVICE_REMOVED => "DXGI_ERROR_DEVICE_REMOVED",
        DXGI_ERROR_DEVICE_RESET => "DXGI_ERROR_DEVICE_RESET",
        DXGI_ERROR_DEVICE_HUNG => "DXGI_ERROR_DEVICE_HUNG",
        DXGI_ERROR_DRIVER_INTERNAL_ERROR => "DXGI_ERROR_DRIVER_INTERNAL_ERROR",
        _ => "an unrecognised removal reason",
    };
    Some(format!("{name}: {reason}"))
}

/// A device on `adapter`, with video support asked for: the first request.
/// The hardware path needs it, and the software path asks for it first so a
/// GPU with a video processor keeps GPU scaling and conversion. Asking for it
/// does not promise it: the video processor is looked for on the device when
/// scaling or conversion needs one (`scale.rs`, `convert.rs`).
pub fn create_device(adapter: &IDXGIAdapter1) -> Result<Device, String> {
    let adapter: IDXGIAdapter = adapter
        .cast()
        .map_err(|e| format!("the adapter is not an IDXGIAdapter: {e}"))?;
    create(
        Some(&adapter),
        D3D_DRIVER_TYPE_UNKNOWN,
        // BGRA because WGC delivers it; VIDEO because the video processor
        // (scaling, and BGRA to NV12) and a hardware encoder run on this
        // device.
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    )
}

/// A device on `adapter` with video support not asked for. For the software
/// encoder only, after the adapter refused [`create_device`]: that encoder
/// reads system memory, and `convert.rs` converts on the CPU.
pub fn create_device_without_video(adapter: &IDXGIAdapter1) -> Result<Device, String> {
    let adapter: IDXGIAdapter = adapter
        .cast()
        .map_err(|e| format!("the adapter is not an IDXGIAdapter: {e}"))?;
    create(
        Some(&adapter),
        D3D_DRIVER_TYPE_UNKNOWN,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    )
}

/// A WARP device with video support not asked for: the last request for the
/// software encoder, for a machine whose adapters refuse every device.
pub fn create_warp_device_without_video() -> Result<Device, String> {
    create(None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT)
}

/// A WARP (software rasteriser) device, for the CI test that has no GPU.
/// Video support is asked for first and dropped if WARP refuses it; the
/// software encoder does not need it.
#[cfg(test)]
pub fn create_warp_device() -> Result<Device, String> {
    create(
        None,
        D3D_DRIVER_TYPE_WARP,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    )
    .or_else(|_| create(None, D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
}

fn create(
    adapter: Option<&IDXGIAdapter>,
    driver: D3D_DRIVER_TYPE,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Result<Device, String> {
    let mut device: Option<ID3D11Device> = None;
    let mut context: Option<ID3D11DeviceContext> = None;
    // SAFETY: the adapter, if any, is live; with an explicit adapter the
    // driver type is UNKNOWN, and the software module is null either way.
    // Both out-parameters are live locals.
    unsafe {
        D3D11CreateDevice(
            adapter,
            driver,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
    }
    .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;
    let device = device.ok_or("D3D11CreateDevice returned no device")?;
    let context = context.ok_or("D3D11CreateDevice returned no context")?;

    // The immediate context is shared between this thread's copies and the
    // encoder's own threads, through the DXGI device manager. Without this
    // the two race on it, and the symptom is corruption rather than an error.
    let multithread: ID3D11Multithread = device
        .cast()
        .map_err(|e| format!("the device has no ID3D11Multithread: {e}"))?;
    // SAFETY: `multithread` is live; the call only sets a flag.
    let _ = unsafe { multithread.SetMultithreadProtected(true) };

    let dxgi: IDXGIDevice = device
        .cast()
        .map_err(|e| format!("the D3D device is not a DXGI device: {e}"))?;
    // SAFETY: `dxgi` is a live DXGI device.
    let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .map_err(|e| format!("CreateDirect3D11DeviceFromDXGIDevice failed: {e}"))?;
    let winrt = inspectable
        .cast()
        .map_err(|e| format!("the WinRT device is not an IDirect3DDevice: {e}"))?;
    Ok(Device {
        device,
        context,
        winrt,
    })
}
