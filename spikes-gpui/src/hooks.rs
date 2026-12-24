#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_ERROR_DEVICE_RESET, DXGI_PRESENT,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIFactory2, IDXGISwapChain,
};
use windows::Win32::System::Memory::{PAGE_PROTECTION_FLAGS, PAGE_READWRITE, VirtualProtect};
use windows::core::{HRESULT, Interface};

type Present = unsafe extern "system" fn(*mut c_void, u32, DXGI_PRESENT) -> HRESULT;
type Resize = unsafe extern "system" fn(*mut c_void, u32, u32, u32, DXGI_FORMAT, u32) -> HRESULT;
type Removed = unsafe extern "system" fn(*mut c_void) -> HRESULT;

static PRESENT: OnceLock<Present> = OnceLock::new();
static RESIZE: OnceLock<Resize> = OnceLock::new();
static REMOVED: OnceLock<Removed> = OnceLock::new();
static LOSE_DEVICE: AtomicBool = AtomicBool::new(false);
static RECORD: Mutex<Record> = Mutex::new(Record {
    drawn: Drawn {
        window: 0,
        revision: 0,
        keys: 0,
        width: 0,
        height: 0,
        scale: 0.0,
    },
    draws: 0,
    frames: Vec::new(),
    resizes: Vec::new(),
    turns: 0,
});

#[derive(Clone, Copy, PartialEq)]
pub struct Drawn {
    pub window: u32,
    pub revision: u64,
    pub keys: usize,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
}

#[derive(Clone, Copy)]
pub struct Buffers {
    pub at: Instant,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy)]
pub struct Frame {
    pub at: Instant,
    pub drawn: Drawn,
}

pub struct Record {
    drawn: Drawn,
    pub draws: usize,
    pub frames: Vec<Frame>,
    pub resizes: Vec<Buffers>,
    pub turns: usize,
}

/// Locks the record of what the program presented.
fn record() -> MutexGuard<'static, Record> {
    RECORD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Notes what a view just drew, so that the next present is known to show it.
///
/// # Arguments
/// * `drawn` - The content of the frame.
pub fn drew(drawn: Drawn) {
    let mut record = record();
    record.drawn = drawn;
    record.draws += 1;
}

/// Empties the record and returns what it held.
pub fn take() -> Record {
    let mut record = record();
    Record {
        drawn: record.drawn,
        draws: std::mem::take(&mut record.draws),
        frames: std::mem::take(&mut record.frames),
        resizes: std::mem::take(&mut record.resizes),
        turns: std::mem::take(&mut record.turns),
    }
}

/// Finds the first recorded frame that meets a condition.
///
/// # Arguments
/// * `wanted` - The condition.
///
/// # Returns
/// The frame, or `None` while there is none.
pub fn find(wanted: impl Fn(&Frame) -> bool) -> Option<Frame> {
    record().frames.iter().find(|frame| wanted(frame)).copied()
}

/// Makes the next check of the graphics device say that it was lost.
pub fn lose_device() {
    LOSE_DEVICE.store(true, Ordering::Release);
}

/// Counts every present, buffer resize and device check of this process.
///
/// # Errors
/// Returns an error when Direct3D does not start or its tables cannot be changed.
pub fn install() -> Result<()> {
    unsafe {
        let mut device: Option<ID3D11Device> = None;
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_WARP,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
        let device = device.context("no Direct3D device")?;
        let factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS::default())?;
        let description = DXGI_SWAP_CHAIN_DESC1 {
            Width: 16,
            Height: 16,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        let chain: IDXGISwapChain = factory
            .CreateSwapChainForComposition(&device, &description, None)?
            .cast()?;
        let methods = Interface::vtable(&chain);
        PRESENT.set(methods.Present).ok();
        RESIZE.set(methods.ResizeBuffers).ok();
        REMOVED
            .set(Interface::vtable(&device).GetDeviceRemovedReason)
            .ok();
        replace(&methods.Present, present as Present)?;
        replace(&methods.ResizeBuffers, resize as Resize)?;
        replace(
            &Interface::vtable(&device).GetDeviceRemovedReason,
            removed as Removed,
        )
    }
}

/// Writes one entry of a table of methods.
///
/// # Arguments
/// * `slot` - The entry.
/// * `method` - What it must call.
///
/// # Errors
/// Returns an error when the page stays read-only.
unsafe fn replace<F>(slot: *const F, method: F) -> Result<()> {
    unsafe {
        let mut before = PAGE_PROTECTION_FLAGS::default();
        VirtualProtect(slot.cast(), size_of::<F>(), PAGE_READWRITE, &mut before)?;
        slot.cast_mut().write_volatile(method);
        VirtualProtect(slot.cast(), size_of::<F>(), before, &mut before)?;
    }
    Ok(())
}

/// Presents a frame and records when it ended.
unsafe extern "system" fn present(this: *mut c_void, sync: u32, flags: DXGI_PRESENT) -> HRESULT {
    let Some(original) = PRESENT.get() else {
        return HRESULT(0);
    };
    let result = unsafe { original(this, sync, flags) };
    let mut record = record();
    let frame = Frame {
        at: Instant::now(),
        drawn: record.drawn,
    };
    record.frames.push(frame);
    result
}

/// Resizes the buffers of a window and records when it ended.
unsafe extern "system" fn resize(
    this: *mut c_void,
    count: u32,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    flags: u32,
) -> HRESULT {
    let Some(original) = RESIZE.get() else {
        return HRESULT(0);
    };
    let result = unsafe { original(this, count, width, height, format, flags) };
    let mut record = record();
    record.resizes.push(Buffers {
        at: Instant::now(),
        width,
        height,
    });
    result
}

/// Checks the device, which GPUI does once per turn of its refresh thread.
unsafe extern "system" fn removed(this: *mut c_void) -> HRESULT {
    record().turns += 1;
    if LOSE_DEVICE.swap(false, Ordering::AcqRel) {
        return DXGI_ERROR_DEVICE_RESET;
    }
    match REMOVED.get() {
        Some(original) => unsafe { original(this) },
        None => HRESULT(0),
    }
}
