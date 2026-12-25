//! The process's own memory.

/// Gives the pages of this process that are not in use right now back to Windows (they come back from the standby list when touched
/// again). For a helper that waits idle between jobs, such as DirectLook between previews: Task Manager showed it holding what the
/// last preview used (issue 440).
pub fn trim_working_set() {
    use windows::Win32::System::Threading::{GetCurrentProcess, SetProcessWorkingSetSize};
    // (both sizes usize::MAX: "remove as many pages as possible", as documented)
    let _ = unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX) };
}

/// Video memory this process holds, summed over every adapter: dedicated (the card's own) and shared (system memory the card
/// may use), in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuMemory {
    pub dedicated: u64,
    pub shared: u64,
}

impl GpuMemory {
    fn add(&mut self, other: GpuMemory) {
        self.dedicated += other.dedicated;
        self.shared += other.shared;
    }
}

/// This process's video memory right now (`IDXGIAdapter3::QueryVideoMemoryInfo`, whose current usage is per process), for
/// telling apart memory the driver caches for a device from memory something still holds. `None` when DXGI cannot be asked at
/// all. Creating the factory makes no device, so asking does not itself allocate on the card.
pub fn gpu_memory() -> Option<GpuMemory> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1};
    use windows::core::Interface;
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
        let mut total = GpuMemory::default();
        let mut asked = false;
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapters1(i) else { break };
            let Ok(adapter) = adapter.cast::<IDXGIAdapter3>() else { continue };
            let mut one = GpuMemory::default();
            for (group, slot) in [(DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut one.dedicated), (DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut one.shared)] {
                let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                if adapter.QueryVideoMemoryInfo(0, group, &mut info).is_ok() {
                    *slot = info.CurrentUsage;
                    asked = true;
                }
            }
            total.add(one);
        }
        asked.then_some(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapters_add_up() {
        let mut total = GpuMemory { dedicated: 10, shared: 1 };
        total.add(GpuMemory { dedicated: 32, shared: 2 });
        assert_eq!(total, GpuMemory { dedicated: 42, shared: 3 });
    }
}
