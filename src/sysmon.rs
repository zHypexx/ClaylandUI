//! Uso di processore e memoria: due letture leggere (GetSystemTimes, GlobalMemoryStatusEx),
//! fatte solo quando servono.

use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::GetSystemTimes;

#[derive(Default, Clone, Copy)]
pub struct SysMon {
    last: Option<(u64, u64)>,
    pub cpu: f32,
    pub ram: f32,
    pub ram_used_gb: f32,
    pub ram_total_gb: f32,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl SysMon {
    /// Aggiorna i valori; restituisce true se sono cambiati in modo visibile.
    pub fn sample(&mut self) -> bool {
        let (oc, or) = (self.cpu.round(), self.ram.round());
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let busy_total = ft(kernel) + ft(user);
                let idle = ft(idle);
                if let Some((li, lt)) = self.last {
                    let dt = busy_total.saturating_sub(lt);
                    let di = idle.saturating_sub(li);
                    if dt > 0 {
                        self.cpu = (100.0 * (1.0 - di as f32 / dt as f32)).clamp(0.0, 100.0);
                    }
                }
                self.last = Some((idle, busy_total));
            }
            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() {
                self.ram = m.dwMemoryLoad as f32;
                let gb = 1024.0 * 1024.0 * 1024.0;
                self.ram_total_gb = m.ullTotalPhys as f32 / gb;
                self.ram_used_gb = (m.ullTotalPhys - m.ullAvailPhys) as f32 / gb;
            }
        }
        self.cpu.round() != oc || self.ram.round() != or
    }
}
