//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`). The shim keeps separate pools by size and use,
//! and takes a piece back when the host destroys the texture placed in it
//! (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn larp_d3d12ma_create(device: *mut c_void, adapter: *mut c_void, block: u64, flags: u32, heaps: *mut *mut c_void) -> HRESULT;
    fn larp_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn larp_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64, pools: *mut [u64; 2]);
    // LarpCity PR #5691: heap compaction.
    fn larp_d3d12ma_where(heaps: *mut c_void, texture: *mut c_void, heap: *mut u64, taken: *mut u64, size: *mut u64);
    fn larp_d3d12ma_sparse(heaps: *mut c_void, most: u64, sparse: *mut u64, cap: u64, count: *mut u64, free: *mut u64);
    fn larp_d3d12ma_relocate(
        heaps: *mut c_void,
        device: *mut c_void,
        old: *mut c_void,
        state: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
    ) -> HRESULT;
    #[cfg(test)]
    fn larp_d3d12ma_info_key_equal(a: *const D3D12_RESOURCE_DESC, b: *const D3D12_RESOURCE_DESC) -> i32;
}

/// `larp_d3d12ma_create`'s flags (`d3d12ma/shim.cpp`).
const INFO_CACHE: u32 = 1;
const NARROW_SEARCH: u32 = 2;

/// Whether the device's answers for a description are kept, and a
/// texture's bytes taken from its placing.
fn info_cache() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXTURE_ALLOC_INFO_CACHE", "placed textures' allocation info asked once")
}

/// Whether the allocator's search of a heap looks only where a texture could fit.
fn narrow_search() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    crate::perf_flags::env_bool(&ON, "LARP_TEXHEAP_FAST_SEARCH", "placed textures' heap search narrowed")
}

fn allocator_flags() -> u32 {
    u32::from(info_cache()) * INFO_CACHE | u32::from(narrow_search()) * NARROW_SEARCH
}

// Larger blocks amortize driver heap creation, but each size pool can
// retain an empty block and compaction normally waits for three top blocks of slack.
// The choice lasts for the run. Allow for a 10-12 GiB launch budget falling
// below 10 GiB while streaming (#871), even with ample room at startup.
const BLOCK: u64 = 64 << 20;
const BLOCK_COMPACT: u64 = 32 << 20;
const BLOCK_STREAMING: u64 = 128 << 20;

fn select_block_size(override_mb: Option<&str>, figures: Option<crate::cardmem::Figures>) -> u64 {
    if let Some(raw) = override_mb
        && let Ok(mb) = raw.trim().parse::<u64>()
        && (8..=256).contains(&mb)
    {
        return mb << 20;
    }
    match crate::cardmem::pressure_figures(figures) {
        Some(f) if f.budget < 10 << 30 || f.target().saturating_sub(f.used) < 4 << 30 => {
            BLOCK_COMPACT
        }
        Some(f) if f.budget > 12 << 30 => BLOCK_STREAMING,
        _ => BLOCK,
    }
}

/// The heap size of the pools now: the allocator's base block
/// (`Allocator::block`), or the default before the first texture.
/// (`crate::mips` `compact` sizes the stranded space by it.)
pub(crate) fn block() -> u64 {
    ALLOCATOR.get().and_then(|a| a.as_ref()).map_or(BLOCK, |a| a.block)
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator {
    raw: *mut c_void,
    block: u64,
}
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    if let Some(a) = ALLOCATOR.get() {
        return a.as_ref();
    }
    // Query budget before entering `OnceLock::get_or_init` to avoid any re-entrancy
    // through `cardmem::look() -> texheap::bytes()`.
    let override_mb = std::env::var("LARP_TEX_BLOCK_MB").ok();
    let block = select_block_size(override_mb.as_deref(), crate::cardmem::figures());
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let mut allocator = std::ptr::null_mut();
                    larp_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), block, allocator_flags(), &mut allocator).ok()?;
                    Ok(Allocator { raw: allocator, block })
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's size-segregated pools \
                         (top block {} MiB)",
                        block >> 20
                    );
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<(ID3D12Resource, u64)> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(allocator.block);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture(
            allocator.raw,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { larp_d3d12ma_bytes(allocator.raw, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The heap `texture` was placed in, as a number (never 0); `None` for a
/// texture with a heap of its own, or one not placed here.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn heap_of(texture: &ID3D12Resource) -> Option<u64> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heap, mut taken, mut size) = (0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run, the texture is the caller's
    // live reference; the out pointers are ours.
    unsafe { larp_d3d12ma_where(allocator.raw, texture.as_raw(), &mut heap, &mut taken, &mut size) };
    (heap != 0).then_some(heap)
}

/// The heaps of the pools for textures that are no targets that hold at
/// most `most_milli` thousandths of their size, those that hold least first
/// (at most `cap`), and the free bytes of the other heaps of those pools.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn sparse(most_milli: u64, cap: usize) -> Option<(Vec<u64>, u64)> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let mut heaps = vec![0u64; cap];
    let (mut count, mut free) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; `heaps` has room for `cap`
    // numbers; the out pointers are ours.
    unsafe { larp_d3d12ma_sparse(allocator.raw, most_milli, heaps.as_mut_ptr(), cap as u64, &mut count, &mut free) };
    heaps.truncate(count as usize);
    Some((heaps, free))
}

/// A texture like `old` (its description, in the copy-destination state),
/// placed in the free space of a heap that holds more than `old`'s heap: no
/// heap is made for it. `None` where there is no such room, or `old` was not
/// placed in a pool's heap. `old` is left as it is: the caller copies it into
/// the new texture and lets it go, and its heap empties with the last.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn relocate(host: &crate::host::Host, old: &ID3D12Resource) -> Option<(ID3D12Resource, u64)> {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COPY_DEST;
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let mut texture = std::ptr::null_mut();
    let mut bytes = 0u64;
    // SAFETY: the allocator, the device and `old` are live; the out pointers
    // are ours.
    let made = unsafe {
        larp_d3d12ma_relocate(
            allocator.raw,
            host.device.as_raw(),
            old.as_raw(),
            D3D12_RESOURCE_STATE_COPY_DEST.0,
            &mut texture,
            &mut bytes,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    crate::made::at("texture moved to a fuller heap", bytes);
    // SAFETY: a reference the call gave us.
    Some((unsafe { ID3D12Resource::from_raw(texture) }, bytes))
}

/// Whether the pools' heaps hold enough free space for their textures to be
/// moved together ([`sparse`], `crate::mips` `compact`): `heaps` bytes of
/// heaps, `taken` of them in pieces. Past [`COMPACT_SLACK_BLOCKS`] heaps'
/// worth and a quarter of the heaps, the free space is stranded in heaps
/// that hold a few textures each. With the card past its target
/// (`card_over`), the quarter is not waited for: the streaming pressure
/// thins textures then. Only past the budget do we accept two blocks
/// of slack, leaving one spare after reclaiming a whole block.
/// (LarpCity PR #5691: heap compaction.)
pub(crate) fn compaction_wanted(heaps: u64, taken: u64, block: u64, card_over: bool) -> bool {
    compaction_wanted_with(heaps, taken, block, card_over, || {
        crate::cardmem::figures().is_some_and(|f| f.over_budget())
    })
}

fn compaction_wanted_with(
    heaps: u64,
    taken: u64,
    block: u64,
    card_over: bool,
    over_budget: impl FnOnce() -> bool,
) -> bool {
    let free = heaps.saturating_sub(taken);
    if block == 0 || free < 2 * block {
        return false;
    }
    if free >= block * COMPACT_SLACK_BLOCKS {
        return card_over || free * 4 >= heaps;
    }
    // The caller reports crossing the target. Only query the budget in
    // the narrow range where the answer changes the decision.
    card_over && over_budget()
}

/// [`compaction_wanted`]'s free space, in heaps. (LarpCity PR #5691.)
const COMPACT_SLACK_BLOCKS: u64 = 3;

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    block_usage().map(|([count, pooled, all, _], _)| [count, pooled, all])
}

/// [Block bytes, allocated bytes] in pool_for order: medium, targets, 4 KiB, large, huge.
pub(crate) type PoolBytes = [[u64; 2]; 5];

/// Sample the pool pairs alongside the totals, without a second statistics walk.
pub(crate) fn block_usage() -> Option<([u64; 4], PoolBytes)> {
    sample_blocks(ALLOCATOR.get()?.as_ref())
}

fn sample_blocks(allocator: Option<&Allocator>) -> Option<([u64; 4], PoolBytes)> {
    let allocator = allocator?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    let mut pools = PoolBytes::default();
    // SAFETY: the allocator is live and the shim writes exactly five pairs.
    unsafe {
        larp_d3d12ma_blocks(allocator.raw, &mut count, &mut pooled, pools.as_mut_ptr());
        larp_d3d12ma_bytes(allocator.raw, &mut all, &mut taken);
    }
    Some(([count, pooled, all, taken], pools))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_allocator_has_no_pool_sample() {
        assert_eq!(sample_blocks(None), None);
    }

    /// The cache's key holds every field of a description: two that differ
    /// in any one are two keys.
    #[cfg(windows)]
    #[test]
    fn every_field_of_a_description_is_in_its_key() {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        let base = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: 512,
            Height: 256,
            DepthOrArraySize: 1,
            MipLevels: 10,
            Format: DXGI_FORMAT_BC7_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        let equal = |a: &D3D12_RESOURCE_DESC, b: &D3D12_RESOURCE_DESC| {
            // SAFETY: two whole descriptions.
            unsafe { larp_d3d12ma_info_key_equal(a, b) == 1 }
        };
        assert!(equal(&base, &base.clone()));
        let changes: [fn(&mut D3D12_RESOURCE_DESC); 11] = [
            |d| d.Dimension = D3D12_RESOURCE_DIMENSION_TEXTURE3D,
            |d| d.Alignment = 4096,
            |d| d.Width = 1024,
            |d| d.Height = 512,
            |d| d.DepthOrArraySize = 6,
            |d| d.MipLevels = 9,
            |d| d.Format = DXGI_FORMAT_R8G8B8A8_UNORM,
            |d| d.SampleDesc.Count = 4,
            |d| d.SampleDesc.Quality = 1,
            |d| d.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE,
            |d| d.Flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ];
        for (i, change) in changes.iter().enumerate() {
            let mut other = base;
            change(&mut other);
            assert!(!equal(&base, &other), "field {i}");
        }
    }

    // LarpCity PR #5691: heap compaction.
    #[test]
    fn compaction_waits_for_stranded_space() {
        const B: u64 = 32 << 20;
        // Full heaps, or one heap's worth free: nothing to gain.
        assert!(!super::compaction_wanted(20 * B, 20 * B, B, false));
        assert!(!super::compaction_wanted(20 * B, 19 * B, B, false));
        // A drive on a 6 GB card: 37 heaps holding 16 heaps' worth.
        assert!(super::compaction_wanted(37 * B, 16 * B, B, false));
        // Three heaps free of forty: under a quarter.
        assert!(!super::compaction_wanted(40 * B, 37 * B, B, false));
        // No heaps, or an allocator not made.
        assert!(!super::compaction_wanted(0, 0, B, false));
        assert!(!super::compaction_wanted(10 * B, 0, 0, false));
    }

    // LarpCity PR #5691: heap compaction.
    #[test]
    fn past_the_cards_target_the_slack_alone_decides() {
        const B: u64 = 32 << 20;
        // 31 heaps with 182 MB free: under a quarter, taken only when the card is over.
        let (heaps, taken) = (31 * B, 31 * B - (182 << 20));
        assert!(!super::compaction_wanted(heaps, taken, B, false));
        assert!(super::compaction_wanted(heaps, taken, B, true));
        assert!(!super::compaction_wanted(10 * B, 0, 0, true));
    }

    #[test]
    fn two_blocks_of_slack_trigger_compaction_only_past_budget() {
        const B: u64 = BLOCK_COMPACT;
        let wanted = |free, over_budget| compaction_wanted_with(40 * B, 40 * B - free, B, true, || over_budget);
        assert!(!wanted(2 * B - 1, true));
        assert!(wanted(2 * B, true));
        assert!(!wanted(2 * B, false));
        assert!(!wanted(3 * B - 1, false));
        assert!(wanted(3 * B, false));
        assert!(!compaction_wanted_with(8 * B, 6 * B, B, false, || unreachable!()));
        assert!(compaction_wanted_with(12 * B, 9 * B, B, false, || unreachable!()));
    }

    unsafe extern "C" {
        fn larp_d3d12ma_fail_growths(count: i32);
        fn larp_d3d12ma_last_refusal() -> u32;
    }

    // Exercise the real placed-resource allocator on WARP. Its block list
    // is only incrementally sorted after a free: a sparse source can precede
    // a fuller destination even though both have an exactly fitting hole.
    #[test]
    fn relocation_tries_the_fuller_compatible_heap_after_skipping_its_own() {
        // The shim's injection of failed map growth is process-wide, so do
        // not race another WARP fixture. No title or physical GPU is needed.
        const CHILD: &str = "LARP_TEST_TEXHEAP_RELOCATION";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", std::thread::current().name().unwrap(), "--nocapture"])
                .env(CHILD, "1")
                .output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(output.status.success() && stdout.contains("1 passed;"),
                "{stdout}{}", String::from_utf8_lossy(&output.stderr));
            return;
        }
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::CreateDXGIFactory1;
        const MIB: u64 = 1 << 20;
        const HEAP: u64 = 16 * MIB;
        // SAFETY: all pointers are for the local WARP device, allocator,
        // and live resources; the shim owns no borrowed fixture outputs.
        unsafe {
            let adapter = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumWarpAdapter::<IDXGIAdapter>()).expect("WARP adapter");
            let mut device: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).expect("WARP device");
            let device = device.unwrap();
            let mut heaps = std::ptr::null_mut();
            larp_d3d12ma_create(device.as_raw(), adapter.as_raw(), HEAP, allocator_flags(), &mut heaps).ok().expect("allocator");
            let allocator = Allocator { raw: heaps, block: HEAP };
            let make_in = |heaps, width, height, expected| {
                let desc = D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width,
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Alignment: D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT as u64,
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                let (mut texture, mut bytes, mut how, mut saved) = (std::ptr::null_mut(), 0, 0, 0);
                larp_d3d12ma_texture(heaps, device.as_raw(), &desc, D3D12_RESOURCE_STATE_COMMON.0, 1,
                    &mut texture, &mut bytes, &mut how, &mut saved).ok().expect("placed fixture texture");
                assert_eq!((bytes, how, saved), (expected, 0, 0));
                ID3D12Resource::from_raw(texture)
            };
            let located_in = |heaps, texture: &ID3D12Resource| {
                let (mut heap, mut taken, mut size) = (0, 0, 0);
                larp_d3d12ma_where(heaps, texture.as_raw(), &mut heap, &mut taken, &mut size);
                assert_ne!(heap, 0);
                (heap, taken, size)
            };
            let relocate_in = |heaps, source: &ID3D12Resource, expected| {
                let (mut texture, mut bytes) = (std::ptr::null_mut(), 0);
                let hr = larp_d3d12ma_relocate(heaps, device.as_raw(), source.as_raw(), D3D12_RESOURCE_STATE_COPY_DEST.0,
                    &mut texture, &mut bytes);
                if hr.is_ok() {
                    assert!(!texture.is_null());
                    assert_eq!(bytes, expected);
                    Some(ID3D12Resource::from_raw(texture))
                } else {
                    assert!(texture.is_null());
                    assert_eq!(bytes, 0);
                    None
                }
            };
            let make = |width, height, expected| make_in(heaps, width, height, expected);
            let located = |texture: &ID3D12Resource| located_in(heaps, texture);
            let relocate = |source: &ID3D12Resource| relocate_in(heaps, source, 5 * MIB);
            // Huge pool, in order: A=15 MiB, B=16 MiB, C=10 MiB.
            let source = make(1024, 1280, 5 * MIB);
            let leaving = make(2048, 1280, 10 * MIB);
            let full = make(2048, 2048, 16 * MIB);
            let fuller = make(2048, 1280, 10 * MIB);
            let (a, _, _) = located(&source);
            let (b, _, _) = located(&full);
            let (c, _, _) = located(&fuller);
            assert_eq!(located(&leaving), (a, 15 * MIB, HEAP));
            assert_ne!(a, b);
            assert_ne!(a, c);
            assert_ne!(b, c);
            drop(leaving);
            assert_eq!(located(&source), (a, 5 * MIB, HEAP));
            assert_eq!(located(&fuller), (c, 10 * MIB, HEAP));

            // A different size class has 5 MiB free too. Its budget is not
            // available to a huge-pool relocation.
            let other = make(1024, 768, 3 * MIB);
            let (_, other_used, other_size) = located(&other);
            assert_eq!((other_used, other_size), (3 * MIB, 8 * MIB));
            let (before, pools_before) = sample_blocks(Some(&allocator)).unwrap();
            assert_eq!(pools_before[4], [3 * HEAP, 31 * MIB]);
            assert_eq!(pools_before[3], [8 * MIB, 3 * MIB]);

            // A compatible hole was found, but attaching the piece can
            // still fail. Return the trial allocation and keep the source.
            larp_d3d12ma_fail_growths(1);
            assert!(relocate(&source).is_none());
            assert_eq!(larp_d3d12ma_last_refusal(), 0, "not a persistent no-fit");
            assert_eq!(located(&source), (a, 5 * MIB, HEAP));
            assert_eq!(sample_blocks(Some(&allocator)).unwrap(), (before, pools_before));
            let moved = relocate(&source).expect("a fuller compatible heap with a fitting hole was skipped");
            assert_eq!(located(&moved), (c, 15 * MIB, HEAP));
            assert_eq!(located(&source), (a, 5 * MIB, HEAP));
            let (after, pools_after) = sample_blocks(Some(&allocator)).unwrap();
            assert_eq!(&after[..3], &before[..3], "a relocation must not grow heaps");
            assert_eq!(pools_after[3], pools_before[3]);
            assert_eq!(pools_after[4], [3 * HEAP, 36 * MIB]);

            // No remaining fuller compatible heap fits. Neither the
            // source's own hole nor another pool's 5 MiB is a destination.
            assert!(relocate(&source).is_none());
            assert_eq!(larp_d3d12ma_last_refusal(), 1, "no compatible fit");
            assert_eq!(sample_blocks(Some(&allocator)).unwrap(), (after, pools_after));
            drop(moved);
            let again = relocate(&source).expect("released compatible hole is available again");
            assert_eq!(located(&again), (c, 15 * MIB, HEAP));
            // A different heap of equal occupancy is not fuller, even
            // with a large enough piece and compatible alignment.
            drop(fuller);
            assert_eq!(located(&again), (c, 5 * MIB, HEAP));
            let equal = sample_blocks(Some(&allocator)).unwrap();
            assert!(relocate(&source).is_none());
            assert_eq!(sample_blocks(Some(&allocator)).unwrap(), equal);

            // Ordinary allocation still uses all holes in its own class,
            // including these same/equally occupied heaps. Only relocation
            // is restricted; no preferred block size or allocation policy changed.
            let regular = make(1024, 1280, 5 * MIB);
            assert!([a, c].contains(&located(&regular).0));
            let (regular_stats, _) = sample_blocks(Some(&allocator)).unwrap();
            assert_eq!(&regular_stats[..3], &equal.0[..3]);
            drop((regular, again, other, full, source));

            // A fresh allocator: byte credit in the compatible pool is
            // still not proof of an actual fit. One heap holds a 6 MiB
            // source; the other holds 22 MiB and two disjoint 5 MiB holes.
            let block = 32 * MIB;
            let mut fragmented = std::ptr::null_mut();
            larp_d3d12ma_create(device.as_raw(), adapter.as_raw(), block, allocator_flags(), &mut fragmented).ok().expect("allocator");
            let fragmented_allocator = Allocator { raw: fragmented, block };
            let make = |width, height, expected| make_in(fragmented, width, height, expected);
            let located = |texture: &ID3D12Resource| located_in(fragmented, texture);
            let relocate = |source: &ID3D12Resource| relocate_in(fragmented, source, 6 * MIB);
            let source = make(1024, 1536, 6 * MIB);
            let fill = make(4096, 1664, 26 * MIB);
            let first_gap = make(1024, 1280, 5 * MIB);
            let separator = make(1024, 1536, 6 * MIB);
            let second_gap = make(1024, 1280, 5 * MIB);
            let held = make(1024, 1536, 6 * MIB);
            let tail = make(2048, 1280, 10 * MIB);
            let source_heap = located(&source).0;
            let dest_heap = located(&separator).0;
            assert_ne!(source_heap, dest_heap);
            assert_eq!(located(&fill), (source_heap, block, block));
            for texture in [&first_gap, &second_gap, &held, &tail] {
                assert_eq!(located(texture), (dest_heap, block, block));
            }
            drop((fill, first_gap, second_gap));
            assert_eq!(located(&source), (source_heap, 6 * MIB, block));
            assert_eq!(located(&separator), (dest_heap, 22 * MIB, block));
            // A different class has a fuller heap and enough free bytes
            // in one range for the same 6 MiB request. It is not eligible.
            let other_left = make(1024, 1024, 4 * MIB);
            let other_right = make(1024, 1024, 4 * MIB);
            let (other_heap, _, _) = located(&other_left);
            assert_eq!(located(&other_right), (other_heap, 8 * MIB, 16 * MIB));
            let before = sample_blocks(Some(&fragmented_allocator)).unwrap();
            assert_eq!(before.1[3], [16 * MIB, 8 * MIB]);
            // The device asked for an exact 6 MiB, 64 KiB-aligned place;
            // 10 MiB total elsewhere is insufficient when neither hole fits.
            assert!(relocate(&source).is_none());
            assert_eq!(larp_d3d12ma_last_refusal(), 1);
            assert_eq!(sample_blocks(Some(&fragmented_allocator)).unwrap(), before);
            drop(separator);
            assert_eq!(located(&held), (dest_heap, 16 * MIB, block));
            let merged = relocate(&source).expect("coalescing the two compatible holes enables relocation");
            assert_eq!(located(&merged), (dest_heap, 22 * MIB, block));
            let after = sample_blocks(Some(&fragmented_allocator)).unwrap();
            assert_eq!(&after.0[..3], &before.0[..3]);
        }
    }

    /// The shim's counts of its heaps grow a map and a list, which throw where
    /// memory is short: the shim answers a failure and gives the allocator's
    /// piece back, and nothing is thrown across to Rust (which would end the
    /// process). On WARP, which every Windows has.
    /// (LarpCity PR #5691.)
    #[test]
    fn a_failed_growth_of_the_shims_counts_is_an_answer_and_gives_the_piece_back() {
        use windows::Win32::Foundation::E_OUTOFMEMORY;
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::Win32::Graphics::Dxgi::CreateDXGIFactory1;
        // SAFETY: plain DXGI and D3D12 calls; the shim's on a device and
        // allocator made here, with pointers to live locals.
        unsafe {
            let Ok(adapter) = CreateDXGIFactory1::<IDXGIFactory4>().and_then(|f| f.EnumWarpAdapter::<IDXGIAdapter>()) else {
                eprintln!("no WARP adapter: skipped");
                return;
            };
            let mut device: Option<ID3D12Device> = None;
            if D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device).is_err() {
                eprintln!("no WARP device: skipped");
                return;
            }
            let device = device.expect("device");
            let mut heaps = std::ptr::null_mut();
            larp_d3d12ma_create(device.as_raw(), adapter.as_raw(), BLOCK_COMPACT, allocator_flags(), &mut heaps).ok().expect("allocator");
            let allocator = Allocator { raw: heaps, block: BLOCK_COMPACT };
            let (_, empty) = sample_blocks(Some(&allocator)).unwrap();
            assert_eq!(empty, [[0, 0]; 5]);
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 64,
                Height: 64,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let place = |texture: &mut *mut c_void| {
                let (mut bytes, mut how, mut saved) = (0, 0, 0);
                larp_d3d12ma_texture(heaps, device.as_raw(), &desc, D3D12_RESOURCE_STATE_COMMON.0, 1, texture, &mut bytes, &mut how, &mut saved)
            };
            let taken = || {
                let (mut all, mut taken) = (0, 0);
                larp_d3d12ma_bytes(heaps, &mut all, &mut taken);
                taken
            };

            // Both tries (on 4 KiB, then at the default alignment) fail to count their piece.
            larp_d3d12ma_fail_growths(2);
            let mut texture = std::ptr::null_mut();
            assert_eq!(place(&mut texture), E_OUTOFMEMORY);
            assert!(texture.is_null());
            assert_eq!(taken(), 0, "the allocator's piece is given back");

            // And the shim works on: no lock is left taken, nothing is counted twice.
            larp_d3d12ma_fail_growths(0);
            place(&mut texture).ok().expect("placed once memory is there");
            let texture = ID3D12Resource::from_raw(texture);
            assert!(taken() > 0);
            let ([_, pooled, _, allocated], pools) = sample_blocks(Some(&allocator)).unwrap();
            assert_eq!(pools.iter().map(|p| p[0]).sum::<u64>(), pooled);
            assert_eq!(pools.iter().map(|p| p[1]).sum::<u64>(), allocated);

            // The sparse heaps' list cannot grow: none is found, nothing is free.
            let (mut sparse, mut count, mut free) = ([0u64; 4], 7, 7);
            larp_d3d12ma_fail_growths(1);
            larp_d3d12ma_sparse(heaps, 1000, sparse.as_mut_ptr(), 4, &mut count, &mut free);
            assert_eq!((count, free), (0, 0));
            larp_d3d12ma_sparse(heaps, 1000, sparse.as_mut_ptr(), 4, &mut count, &mut free);
            assert_eq!(count, 1, "the heap the texture is in, once the list can grow");

            drop(texture);
            assert_eq!(taken(), 0);
        }
    }

    #[test]
    fn streaming_blocks_require_budget_and_headroom() {
        const GIB: u64 = 1 << 30;
        let card = |budget, used| Some(crate::cardmem::Figures { budget, used, system: 16 * GIB });
        assert_eq!(select_block_size(None, None), BLOCK);
        assert_eq!(select_block_size(None, card(0, GIB)), BLOCK);
        assert_eq!(select_block_size(Some("32"), card(0, GIB)), BLOCK_COMPACT);
        assert_eq!(select_block_size(None, card(14 * GIB, GIB)), BLOCK_STREAMING);
        assert_eq!(select_block_size(None, card(7 * GIB, GIB)), BLOCK_COMPACT);
        assert_eq!(select_block_size(None, card(10 * GIB - 1, 0)), BLOCK_COMPACT);
        assert_eq!(select_block_size(None, card(10 * GIB, 0)), BLOCK);
        assert_eq!(select_block_size(None, card(12 * GIB, 0)), BLOCK);
        assert_eq!(select_block_size(None, card(12 * GIB + 1, 0)), BLOCK_STREAMING);
        for (budget, expected) in [(11 * GIB, BLOCK), (16 * GIB, BLOCK_STREAMING)] {
            let used = card(budget, 0).unwrap().target() - 4 * GIB;
            assert_eq!(select_block_size(None, card(budget, used)), expected);
            assert_eq!(select_block_size(None, card(budget, used + 1)), BLOCK_COMPACT);
            assert_eq!(select_block_size(None, card(budget, budget + 1)), BLOCK_COMPACT);
        }
    }

    #[test]
    fn launch_block_allows_compaction_after_a_budget_drop() {
        // #871: the budget fell to 9864 MiB with 10195 MiB in use. The
        // original 128 MiB blocks left 375 MiB just below the normal slack gate.
        let launch = crate::cardmem::Figures {
            budget: 11175 << 20,
            system: 11175 << 20,
            used: 1295 << 20,
        };
        let block = select_block_size(None, Some(launch));
        assert_eq!(block, BLOCK);
        assert!(compaction_wanted(1408 << 20, 1033 << 20, block, true));
        assert!(!compaction_wanted_with(1408 << 20, 1033 << 20, BLOCK_STREAMING, true, || false));
        assert!(compaction_wanted_with(1408 << 20, 1033 << 20, BLOCK_STREAMING, true, || true));
    }

    #[test]
    fn explicit_block_size_takes_precedence_over_budget() {
        let small = Some(crate::cardmem::Figures { budget: 5 << 30, used: 0, system: 16 << 30 });
        let roomy = Some(crate::cardmem::Figures { budget: 16 << 30, used: 0, system: 16 << 30 });
        assert_eq!(select_block_size(Some(" 8 "), roomy), 8 << 20);
        assert_eq!(select_block_size(Some("256"), small), 256 << 20);
        assert_eq!(select_block_size(Some("128"), None), BLOCK_STREAMING);
        assert_eq!(select_block_size(Some("auto"), None), BLOCK);
        assert_eq!(select_block_size(Some("7"), small), BLOCK_COMPACT);
        assert_eq!(select_block_size(Some("257"), roomy), BLOCK_STREAMING);
    }
}
