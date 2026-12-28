//! Windows GPU Engine counters. Each instance describes one process on one engine.
use std::collections::HashMap;
use std::time::Instant;
use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Performance::*;
use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};

use super::GpuProcess;

pub(super) struct Query {
    handle: PDH_HQUERY,
    counter: PDH_HCOUNTER,
    buffer: Vec<PDH_FMT_COUNTERVALUE_ITEM_W>,
    last_sample: Instant,
    primed: bool,
}

impl Query {
    pub(super) fn new() -> Option<Self> {
        let mut handle = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } != 0 {
            return None;
        }
        let mut query = Self { handle, counter: PDH_HCOUNTER::default(), buffer: Vec::new(), last_sample: Instant::now(), primed: false };
        let status = unsafe { PdhAddEnglishCounterW(handle, w!(r"\GPU Engine(*)\Utilization Percentage"), 0, &mut query.counter) };
        (status == 0).then_some(query)
    }

    pub(super) fn last_sample(&self) -> Instant {
        self.last_sample
    }

    pub(super) fn is_primed(&self) -> bool {
        self.primed
    }

    pub(super) fn sample(&mut self, processes: bool) -> Option<(f32, Vec<GpuProcess>)> {
        self.last_sample = Instant::now();
        if unsafe { PdhCollectQueryData(self.handle) } != 0 {
            self.primed = false;
            return None;
        }
        if !std::mem::replace(&mut self.primed, true) {
            return None;
        }

        let item_size = size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>();
        for _ in 0..3 {
            let mut bytes = (self.buffer.len() * item_size) as u32;
            let mut count = 0;
            let buffer = (!self.buffer.is_empty()).then(|| self.buffer.as_mut_ptr());
            let status = unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut bytes, &mut count, buffer) };
            match status {
                0 => {
                    let rows = self.buffer.get(..count as usize)?;
                    let instances = rows.iter().filter_map(|row| {
                        if !matches!(row.FmtValue.CStatus, PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA) || row.szName.is_null() {
                            return None;
                        }
                        // PDH stores null-terminated instance names in the supplied buffer.
                        let name = unsafe { PCWSTR(row.szName.0).to_string().ok()? };
                        Some((name, unsafe { row.FmtValue.Anonymous.doubleValue }))
                    });
                    return summarize(instances, processes.then_some(executable));
                }
                PDH_MORE_DATA => self.buffer.resize((bytes as usize).div_ceil(item_size), PDH_FMT_COUNTERVALUE_ITEM_W::default()),
                _ => return None,
            }
        }
        None
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe { PdhCloseQuery(self.handle) };
    }
}

fn executable(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buffer.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        read.ok()?;
        Some(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

fn summarize(instances: impl IntoIterator<Item = (String, f64)>, mut executable: Option<impl FnMut(u32) -> Option<String>>) -> Option<(f32, Vec<GpuProcess>)> {
    let mut engines = HashMap::<String, f64>::new();
    let mut names = HashMap::new();
    let mut applications = HashMap::<String, HashMap<String, f64>>::new();
    for (instance, used) in instances {
        if !used.is_finite() || used < 0.0 {
            continue;
        }
        let Some((process, engine)) = instance.split_once("_luid_") else { continue };
        // Retain the adapter LUID, physical GPU, and engine ID, but omit the process ID and type.
        let Some((engine, _)) = engine.split_once("_engtype_") else { continue };
        *engines.entry(engine.to_owned()).or_default() += used;
        let Some(resolve) = executable.as_mut() else { continue };
        let Some(pid) = process.strip_prefix("pid_").and_then(|pid| pid.parse().ok()) else { continue };
        if let Some(exe) = names.entry(pid).or_insert_with(|| resolve(pid)) {
            *applications.entry(exe.clone()).or_default().entry(engine.to_owned()).or_default() += used;
        }
    }
    let fraction = |percent: f64| (percent / 100.0).min(1.0) as f32;
    let load = fraction(engines.into_values().reduce(f64::max)?);
    let mut top: Vec<_> = applications.into_iter().filter_map(|(exe, engines)| Some(GpuProcess { exe, load: fraction(engines.into_values().reduce(f64::max)?) })).collect();
    top.sort_by(|a, b| b.load.total_cmp(&a.load).then(a.exe.cmp(&b.exe)));
    top.truncate(6);
    Some((load, top))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_processes_on_the_same_engine_but_keeps_engines_and_adapters_separate() {
        let rows = [
            ("pid_1_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 20.0),
            ("pid_2_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 45.0),
            ("pid_2_luid_0x0_0x1_phys_0_eng_1_engtype_Copy", 50.0),
            ("pid_2_luid_0x0_0x2_phys_0_eng_0_engtype_3D", 55.0),
            ("pid_2_luid_0x0_0x1_phys_1_eng_0_engtype_3D", 35.0),
            ("pid_3_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 0.0),
            ("pid_4_luid_0x0_0x1_phys_0_eng_0_engtype_3D", f64::NAN),
            ("unknown", 100.0),
        ];
        let instances = || rows.map(|(name, used)| (name.into(), used));
        let disabled = None::<fn(u32) -> Option<String>>;
        assert_eq!(summarize(instances(), disabled), Some((0.65, vec![])));
        let (load, apps) = summarize(instances(), Some(|_| Some("browser.exe".into()))).unwrap();
        assert_eq!(load, 0.65);
        assert_eq!(apps, [GpuProcess { exe: "browser.exe".into(), load: 0.65 }]);
        let (_, apps) = summarize(instances(), Some(|pid| Some(format!("{pid}.exe")))).unwrap();
        assert_eq!(apps, [GpuProcess { exe: "2.exe".into(), load: 0.55 }, GpuProcess { exe: "1.exe".into(), load: 0.2 }, GpuProcess { exe: "3.exe".into(), load: 0.0 }]);
        assert_eq!(summarize([], disabled), None);
    }

    #[test]
    #[ignore = "requires the Windows GPU Engine counter on a machine with a supported graphics driver"]
    fn reads_live_gpu_load() {
        let mut sampler = super::super::Sampler::default();
        let first = sampler.sample(false, false, true, false);
        assert!(first.gpu.is_none() && first.gpu_warming);
        for _ in 0..5 {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let stats = sampler.sample(false, false, true, true);
            if let Some(load) = stats.gpu.filter(|_| !stats.gpu_processes.is_empty()) {
                assert!(!stats.gpu_warming);
                assert!((0.0..=1.0).contains(&load));
                assert!(stats.gpu_processes.len() <= 6);
                assert!(stats.gpu_processes.iter().all(|p| !p.exe.is_empty() && (0.0..=load).contains(&p.load)));
                assert!(stats.gpu_processes.windows(2).all(|pair| pair[0].load >= pair[1].load));
                assert!(sampler.sample(false, false, false, false).gpu.is_none());
                eprintln!("GPU utilization: {:.2}%, {} applications", load * 100.0, stats.gpu_processes.len());
                return;
            }
        }
        panic!("Windows returned no usable GPU Engine samples");
    }
}
