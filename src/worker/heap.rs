//! Heap sampling: which code holds a process's heap, measured inside it. A
//! binary that installs [`Sampled`] as its global allocator records, about
//! once per [`RATE`] bytes allocated, the allocation's call stack until it is
//! freed; [`report`] sums the live samples by stack, so the heap a long-running
//! worker holds can be read without stopping it or attaching a profiler.

use std::alloc::{GlobalAlloc, Layout, System};
use vendetta_protocol::rpc::control::Report;
#[cfg(all(target_os = "linux", target_env = "gnu"))]
use vendetta_protocol::rpc::control::Site;

/// The mean bytes allocated between two samples.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub const RATE: usize = 256 * 1024;
/// The deepest stack a sample keeps.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub const DEPTH: usize = 32;

/// The system allocator, sampled where it can be: glibc on Linux.
pub struct Sampled;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
mod imp {
    use super::{DEPTH, RATE};
    use std::{
        cell::Cell,
        collections::HashMap,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
    };

    pub struct Sample {
        pub weight: usize,
        pub frames: [usize; DEPTH],
        pub depth: usize,
    }

    /// The live samples, and how many fall in each [`FILTER`] bit.
    pub struct Samples {
        pub by_block: HashMap<usize, Sample>,
        slots: Vec<u16>,
    }

    /// One bit per address hash, set while a live sample may hash there: a
    /// free reads one bit, 8 KB in all so it stays in cache, and takes the
    /// lock only when its address may be sampled.
    const SLOTS: usize = 1 << 16;
    static FILTER: Filter = Filter([const { AtomicU64::new(0) }; SLOTS / 64]);
    /// Its own cache lines: the other statics beside it change.
    #[repr(align(64))]
    struct Filter([AtomicU64; SLOTS / 64]);
    pub static SAMPLES: Mutex<Option<Samples>> = Mutex::new(None);
    /// Set once the unwinder was loaded, outside any allocation.
    pub static READY: AtomicBool = AtomicBool::new(false);

    thread_local! {
        /// Bytes until this thread's next sample.
        static LEFT: Cell<isize> = const { Cell::new(RATE as isize) };
        static SEED: Cell<u64> = const { Cell::new(0) };
        /// Inside the sampler: what it allocates is not sampled.
        static BUSY: Cell<bool> = const { Cell::new(false) };
    }

    /// Whether this thread is inside the sampler, or ending: its own
    /// allocations and frees pass straight through, so its lock is never
    /// taken twice.
    pub fn busy() -> bool {
        BUSY.try_with(Cell::get).unwrap_or(true)
    }

    /// Runs `f` as the sampler.
    pub fn quietly<T>(f: impl FnOnce() -> T) -> T {
        let was = BUSY.try_with(|busy| busy.replace(true)).unwrap_or(true);
        let out = f();
        if !was {
            let _ = BUSY.try_with(|busy| busy.set(false));
        }
        out
    }

    fn slot(ptr: usize) -> usize {
        (ptr.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 48) & (SLOTS - 1)
    }

    fn bit(slot: usize) -> (&'static AtomicU64, u64) {
        (&FILTER.0[slot / 64], 1 << (slot % 64))
    }

    /// The next gap: uniform around [`RATE`], so periodic allocations do not
    /// alias with it.
    fn gap() -> isize {
        let seed = SEED
            .try_with(|seed| {
                let mut x = seed.get();
                if x == 0 {
                    x = (seed as *const _ as u64) | 1;
                }
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                seed.set(x);
                x
            })
            .unwrap_or(1);
        (RATE / 2 + (seed as usize % RATE)) as isize
    }

    /// Counts `size` against this thread's gap; records a sample of `ptr`
    /// when the gap runs out. Every allocation passes here: it touches one
    /// thread-local counter, and the rest waits for the gap's end.
    #[inline]
    pub fn allocated(ptr: *mut u8, size: usize) {
        let rest = LEFT
            .try_with(|left| {
                let rest = left.get() - size as isize;
                left.set(rest);
                rest
            })
            .unwrap_or(1);
        if rest <= 0 {
            due(ptr, size);
        }
    }

    /// A gap ran out: a new one starts, and `ptr` is sampled unless sampling
    /// has not started or this is the sampler's own allocation.
    #[cold]
    #[inline(never)]
    fn due(ptr: *mut u8, size: usize) {
        let _ = LEFT.try_with(|left| left.set(gap()));
        if READY.load(Ordering::Relaxed) && !busy() {
            record(ptr as usize, size, None);
        }
    }

    /// Records `ptr`, carrying `frames` over when a sampled block moved.
    fn record(ptr: usize, size: usize, moved: Option<Sample>) {
        if BUSY.try_with(|busy| busy.replace(true)).unwrap_or(true) {
            return;
        }
        let sample = moved.unwrap_or_else(|| {
            let mut frames = [0usize; DEPTH];
            // SAFETY: the buffer holds DEPTH pointers.
            let depth = unsafe {
                libc::backtrace(frames.as_mut_ptr() as *mut *mut libc::c_void, DEPTH as i32)
            }
            .max(0) as usize;
            Sample {
                // A sample stands for the bytes allocated since the last one.
                weight: size.max(RATE),
                frames,
                depth,
            }
        });
        if let Ok(mut samples) = SAMPLES.lock() {
            let samples = samples.get_or_insert_with(|| Samples {
                by_block: HashMap::new(),
                slots: vec![0; SLOTS],
            });
            let slot = slot(ptr);
            if samples.by_block.insert(ptr, sample).is_none() {
                samples.slots[slot] += 1;
                let (word, mask) = bit(slot);
                word.fetch_or(mask, Ordering::Relaxed);
            }
        }
        let _ = BUSY.try_with(|busy| busy.set(false));
    }

    /// Drops `ptr`'s sample, if it has one, and returns it.
    #[inline]
    pub fn freed(ptr: *mut u8) -> Option<Sample> {
        let slot = slot(ptr as usize);
        let (word, mask) = bit(slot);
        if word.load(Ordering::Relaxed) & mask == 0 {
            return None;
        }
        unsample(ptr as usize, slot)
    }

    #[cold]
    #[inline(never)]
    fn unsample(ptr: usize, slot: usize) -> Option<Sample> {
        if busy() {
            return None;
        }
        let mut samples = SAMPLES.lock().ok()?;
        let samples = samples.as_mut()?;
        let sample = samples.by_block.remove(&ptr)?;
        samples.slots[slot] -= 1;
        if samples.slots[slot] == 0 {
            let (word, mask) = bit(slot);
            word.fetch_and(!mask, Ordering::Relaxed);
        }
        Some(sample)
    }

    /// A sampled block that moved keeps its stack, at its new size.
    pub fn moved(ptr: *mut u8, size: usize, mut sample: Sample) {
        sample.weight = size.max(RATE);
        record(ptr as usize, size, Some(sample));
    }

    /// A sample taken off a block that stayed goes back as it was.
    pub fn kept(ptr: *mut u8, sample: Sample) {
        record(ptr as usize, 0, Some(sample));
    }
}

unsafe impl GlobalAlloc for Sampled {
    #[inline]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as the caller's.
        let ptr = unsafe { System.alloc(layout) };
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        if !ptr.is_null() {
            imp::allocated(ptr, layout.size());
        }
        ptr
    }

    #[inline]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as the caller's.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        if !ptr.is_null() {
            imp::allocated(ptr, layout.size());
        }
        ptr
    }

    #[inline]
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        imp::freed(ptr);
        // SAFETY: as the caller's.
        unsafe { System.dealloc(ptr, layout) }
    }

    #[inline]
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // The sample comes off before the block moves: once freed, its
        // address may be another thread's new block.
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        let sample = imp::freed(ptr);
        // SAFETY: as the caller's.
        let new = unsafe { System.realloc(ptr, layout, new_size) };
        #[cfg(all(target_os = "linux", target_env = "gnu"))]
        match (sample, new.is_null()) {
            // A failed realloc leaves the block where it was.
            (Some(sample), true) => imp::kept(ptr, sample),
            (Some(sample), false) => imp::moved(new, new_size, sample),
            (None, true) => {}
            (None, false) => imp::allocated(new, new_size.saturating_sub(layout.size())),
        }
        new
    }
}

/// Starts sampling in a process whose global allocator is [`Sampled`]: loads
/// the unwinder first, which allocates. Call once early in `main`.
pub fn start() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        let mut frames = [std::ptr::null_mut(); 2];
        // SAFETY: the buffer holds two pointers.
        unsafe { libc::backtrace(frames.as_mut_ptr(), 2) };
        imp::READY.store(true, std::sync::atomic::Ordering::Release);
    }
}

/// The heap now: glibc's counts and the live samples by stack, at most `top`
/// sites.
#[cfg_attr(
    not(all(target_os = "linux", target_env = "gnu")),
    allow(unused_variables, unused_mut)
)]
pub fn report(top: usize) -> Report {
    let mut report = Report::default();
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: reads glibc's counters.
        let info = unsafe { libc::mallinfo2() };
        report.in_use = info.uordblks as u64;
        report.free = info.fordblks as u64;
        report.mapped = info.hblkhd as u64;
        report.sampling = imp::READY.load(std::sync::atomic::Ordering::Acquire);
        // Copy the stacks out first: the lock is not held while formatting.
        let stacks: Vec<(usize, Vec<usize>)> = imp::quietly(|| {
            let samples = imp::SAMPLES.lock().unwrap_or_else(|e| e.into_inner());
            samples
                .iter()
                .flat_map(|samples| samples.by_block.values())
                .map(|s| (s.weight, s.frames[..s.depth].to_vec()))
                .collect()
        });
        let mut sites: std::collections::HashMap<Vec<usize>, (u64, u64)> = Default::default();
        for (weight, frames) in stacks {
            let site = sites.entry(frames).or_default();
            site.0 += weight as u64;
            site.1 += 1;
        }
        let mut sites: Vec<_> = sites.into_iter().collect();
        sites.sort_by_key(|site| std::cmp::Reverse(site.1.0));
        let maps = Maps::read();
        report.sites = sites
            .into_iter()
            .take(top)
            .map(|(frames, (bytes, samples))| Site {
                bytes,
                samples,
                frames: frames
                    .into_iter()
                    // The first frames are the sampler's own.
                    .filter_map(|ip| maps.name(ip))
                    .filter(|frame| !frame.contains("libc.so"))
                    .collect(),
            })
            .collect();
    }
    report
}

/// The process's file mappings, to name a return address by the address
/// `addr2line` reads: its offset from where its file was loaded.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
struct Maps(Vec<(usize, usize, usize, String)>);

#[cfg(all(target_os = "linux", target_env = "gnu"))]
impl Maps {
    fn read() -> Self {
        let text = std::fs::read_to_string("/proc/self/maps").unwrap_or_default();
        let mut maps: Vec<(usize, usize, usize, String)> = Vec::new();
        let mut bases: std::collections::HashMap<String, usize> = Default::default();
        for line in text.lines() {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let (Some(range), Some(offset), Some(path)) =
                (fields.first(), fields.get(2), fields.get(5))
            else {
                continue;
            };
            if !path.starts_with('/') {
                continue;
            }
            let (Some((start, end)), Ok(offset)) =
                (range.split_once('-'), usize::from_str_radix(offset, 16))
            else {
                continue;
            };
            let (Ok(start), Ok(end)) = (
                usize::from_str_radix(start, 16),
                usize::from_str_radix(end, 16),
            ) else {
                continue;
            };
            // A position-independent file is loaded from its address 0.
            if offset == 0 {
                bases.entry((*path).to_owned()).or_insert(start);
            }
            maps.push((start, end, 0, (*path).to_owned()));
        }
        for map in &mut maps {
            map.2 = bases.get(&map.3).copied().unwrap_or(0);
        }
        Self(maps)
    }

    /// A return address points past its call: one back names the call.
    fn name(&self, ip: usize) -> Option<String> {
        let ip = ip.checked_sub(1)?;
        self.0
            .iter()
            .find(|(start, end, ..)| (*start..*end).contains(&ip))
            .map(|(_, _, base, path)| format!("{path}+{:#x}", ip - base))
    }
}

#[cfg(all(test, target_os = "linux", target_env = "gnu"))]
mod tests {
    use super::*;

    #[test]
    fn samples_follow_live_blocks_and_leave_with_them() {
        start();
        let layout = Layout::from_size_align(RATE * 4, 8).unwrap();
        // SAFETY: a non-zero layout, freed below with the same one.
        let ptr = unsafe { Sampled.alloc(layout) };
        assert!(!ptr.is_null());
        assert!(
            imp::SAMPLES
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|s| s.by_block.contains_key(&(ptr as usize))),
            "a block past the rate is always sampled"
        );
        let report = report(1000);
        assert!(report.sampling);
        let site = report
            .sites
            .iter()
            .find(|site| site.bytes >= (RATE * 4) as u64)
            .expect("its site is listed");
        assert!(site.frames.iter().all(|frame| frame.contains("+0x")));
        // Moved, it keeps its sample; freed, the sample goes.
        // SAFETY: ptr came from alloc with this layout.
        let moved = unsafe { Sampled.realloc(ptr, layout, RATE * 8) };
        assert!(
            imp::SAMPLES
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .by_block
                .contains_key(&(moved as usize))
        );
        // SAFETY: moved came from realloc to this size.
        unsafe { Sampled.dealloc(moved, Layout::from_size_align(RATE * 8, 8).unwrap()) };
        assert!(
            !imp::SAMPLES
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .by_block
                .contains_key(&(moved as usize))
        );
    }
}
