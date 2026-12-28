//! NVIDIA's driver provides temperature and dedicated memory through NVML.
use super::GpuTelemetry;
use std::ffi::c_void;
use windows::core::{s, w, PCSTR};
use windows::Win32::Foundation::{FreeLibrary, FARPROC, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};

type Device = *mut c_void;
type Status = i32;
type Init = unsafe extern "C" fn() -> Status;
type Handle = unsafe extern "C" fn(u32, *mut Device) -> Status;
type Temperature = unsafe extern "C" fn(Device, u32, *mut u32) -> Status;
type MemoryInfo = unsafe extern "C" fn(Device, *mut Memory) -> Status;

#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

struct Library(HMODULE);

impl Library {
    fn find(&self, name: PCSTR) -> FARPROC {
        unsafe { GetProcAddress(self.0, name) }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

pub(super) struct Nvml {
    _library: Library,
    shutdown: Init,
    handle: Handle,
    temperature: Temperature,
    memory: MemoryInfo,
}

impl Nvml {
    pub(super) fn new() -> Option<Self> {
        let library = Library(unsafe { LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()? });
        // The exports and their signatures are defined by nvml.h.
        unsafe {
            let init: Init = std::mem::transmute(library.find(s!("nvmlInit_v2"))?);
            let shutdown: Init = std::mem::transmute(library.find(s!("nvmlShutdown"))?);
            let handle: Handle = std::mem::transmute(library.find(s!("nvmlDeviceGetHandleByIndex_v2"))?);
            let temperature: Temperature = std::mem::transmute(library.find(s!("nvmlDeviceGetTemperature"))?);
            let memory: MemoryInfo = std::mem::transmute(library.find(s!("nvmlDeviceGetMemoryInfo"))?);
            if init() != 0 {
                return None;
            }
            Some(Self { _library: library, shutdown, handle, temperature, memory })
        }
    }

    pub(super) fn sample(&self) -> GpuTelemetry {
        let mut device = std::ptr::null_mut();
        unsafe {
            if (self.handle)(0, &mut device) != 0 || device.is_null() {
                return GpuTelemetry::default();
            }
            let mut temperature = 0;
            let temperature_c = ((self.temperature)(device, 0, &mut temperature) == 0).then_some(temperature);
            let mut memory = Memory::default();
            let vram = ((self.memory)(device, &mut memory) == 0 && memory.total > 0 && memory.used <= memory.total).then_some((memory.used, memory.total));
            GpuTelemetry { temperature_c, vram }
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe { (self.shutdown)() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires an NVIDIA GPU and NVML"]
    fn reads_live_gpu_temperature_and_vram() {
        let mut sampler = super::super::Sampler::default();
        let bar = sampler.sample(false, false, true, false);
        assert!(bar.gpu_processes.is_empty());
        let reading = bar.gpu_telemetry;
        assert!((1..=120).contains(&reading.temperature_c.expect("GPU temperature")));
        let (used, total) = reading.vram.expect("GPU memory");
        assert!(used <= total && total > 0);
        assert_eq!(sampler.sample(false, false, false, false).gpu_telemetry, GpuTelemetry::default());
        eprintln!("GPU telemetry: {} °C, {} / {} MiB", reading.temperature_c.unwrap(), used >> 20, total >> 20);
    }
}
