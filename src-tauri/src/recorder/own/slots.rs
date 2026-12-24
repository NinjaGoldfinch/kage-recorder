//! How many slots a recording has, and when it may have more.
//!
//! A slot is a texture a frame from WGC is copied into and the encoder may
//! hold until it has read it (`win/capture.rs`), and, for a hardware encoder
//! taking textures, an NV12 texture beside it (`win/convert.rs`). A recording
//! starts with [`START`] of them. Only a frame that finds none free grows the
//! pool, by [`STEP`], up to a cap worked out from the adapter's dedicated video
//! memory, so a machine that never runs out keeps the 8 it always had and a
//! card with little memory is not squeezed for frames it would not use.
//!
//! The pool never shrinks during a recording. Pure: the I/O is `win/session.rs`.
//!
//! The step, the cap and the share are proposals, not measurements.

/// Slots a recording starts with.
pub const START: usize = 8;

/// Slots added each time a frame finds none free.
pub const STEP: usize = 4;

/// The most slots a pool ever has, whatever the card. The video processors
/// keep at most 32 views each (`win/scale.rs`), one per slot or NV12 texture:
/// above that they would be cleared and made again as frames came.
pub const CEILING: usize = 32;

/// The pool may use at most `1 / VRAM_SHARE` of the adapter's dedicated video
/// memory.
pub const VRAM_SHARE: u64 = 32;

/// The variable that sets the starting size in a **devtools** build, so the
/// growth can be exercised on a machine whose encoder never falls behind. A
/// release build never reads it.
pub const START_ENV: &str = "KAGE_SLOT_POOL_START";

/// What one slot costs in video memory: its BGRA texture, and with texture
/// input an NV12 texture too (`nv12_per_slot`).
pub fn slot_bytes(width: u32, height: u32, nv12_per_slot: bool) -> u64 {
    let pixels = u64::from(width) * u64::from(height);
    pixels * 4 + if nv12_per_slot { pixels * 3 / 2 } else { 0 }
}

/// The most slots a pool may grow to on an adapter with `dedicated` bytes of
/// dedicated video memory: [`VRAM_SHARE`]'s share of it over `slot_bytes`,
/// between [`START`] and [`CEILING`]. An adapter with none (WARP, the Basic
/// Render Driver) or little (integrated graphics) gets [`START`]: no growth.
pub fn cap(dedicated: u64, slot_bytes: u64) -> usize {
    if slot_bytes == 0 {
        return START;
    }
    let fits = dedicated / VRAM_SHARE / slot_bytes;
    fits.clamp(START as u64, CEILING as u64) as usize
}

/// The size to grow a pool of `current` slots to, or `None` at its `cap`.
pub fn grow(current: usize, cap: usize) -> Option<usize> {
    let next = (current + STEP).min(cap);
    (next > current).then_some(next)
}

/// The starting size the override asks for: only in a devtools build, and
/// only a whole number from 2 to [`START`]. Anything else is ignored. Pure,
/// like `select::software_forced`.
pub fn start_override(devtools: bool, value: Option<&str>) -> Option<usize> {
    if !devtools {
        return None;
    }
    let n: usize = value?.parse().ok()?;
    (2..=START).contains(&n).then_some(n)
}

/// [`start_override`] for this build, reading the variable through `lookup`.
/// A build without `devtools` returns before `lookup` is called.
pub fn start_override_in_this_build(lookup: impl FnOnce(&str) -> Option<String>) -> Option<usize> {
    if !cfg!(feature = "devtools") {
        return None;
    }
    start_override(true, lookup(START_ENV).as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

    #[test]
    fn a_slot_costs_its_bgra_texture_and_with_texture_input_an_nv12_one() {
        assert_eq!(slot_bytes(2560, 1440, false), 14_745_600);
        assert_eq!(slot_bytes(2560, 1440, true), 20_275_200);
        assert_eq!(slot_bytes(1920, 1080, true), 11_404_800);
    }

    #[test]
    fn the_cap_is_a_share_of_dedicated_memory_by_the_formulas_own_answer() {
        // 17_179_869_184 / 32 / 20_275_200 = 26.48
        assert_eq!(cap(16 * GIB, 20_275_200), 26);
        // 4_294_967_296 / 32 / 11_404_800 = 11.77
        assert_eq!(cap(4 * GIB, 11_404_800), 11);
        // 12_884_901_888 / 32 / 20_275_200 = 19.86
        assert_eq!(cap(12 * GIB, 20_275_200), 19);
    }

    #[test]
    fn little_or_no_memory_never_grows() {
        assert_eq!(cap(0, 20_275_200), START);
        assert_eq!(cap(2 * GIB, 20_275_200), START);
        assert_eq!(cap(2 * GIB, 11_404_800), START);
    }

    #[test]
    fn the_ceiling_holds() {
        assert_eq!(cap(16 * GIB, 11_404_800), CEILING);
        assert_eq!(cap(u64::MAX, 1), CEILING);
    }

    #[test]
    fn a_zero_slot_size_divides_by_nothing() {
        assert_eq!(cap(16 * GIB, 0), START);
        assert_eq!(slot_bytes(0, 0, true), 0);
    }

    #[test]
    fn the_pool_steps_up_to_the_cap_and_stops() {
        let mut pool = START;
        let mut seen = vec![pool];
        while let Some(next) = grow(pool, 26) {
            pool = next;
            seen.push(pool);
        }
        assert_eq!(seen, vec![8, 12, 16, 20, 24, 26]);
        assert_eq!(grow(26, 26), None);
        assert_eq!(grow(START, START), None);
        assert_eq!(grow(10, 8), None, "a cap below the pool never shrinks it");
    }

    #[test]
    fn the_starting_size_is_a_devtools_whole_number_from_2_to_8() {
        assert_eq!(START_ENV, "KAGE_SLOT_POOL_START");
        assert_eq!(start_override(true, Some("2")), Some(2));
        assert_eq!(start_override(true, Some("8")), Some(8));
        for value in [None, Some(""), Some("1"), Some("9"), Some("0"), Some("-3")] {
            assert_eq!(start_override(true, value), None, "{value:?}");
        }
        for value in [Some("2.5"), Some("two"), Some(" 4"), Some("4 ")] {
            assert_eq!(start_override(true, value), None, "{value:?}");
        }
        assert_eq!(start_override(false, Some("2")), None);
    }

    #[test]
    fn a_build_without_devtools_never_reads_the_variable() {
        if cfg!(feature = "devtools") {
            let set = |name: &str| (name == START_ENV).then(|| "2".to_string());
            assert_eq!(start_override_in_this_build(set), Some(2));
        } else {
            assert_eq!(
                start_override_in_this_build(|name| panic!("read {name}")),
                None
            );
        }
    }
}
