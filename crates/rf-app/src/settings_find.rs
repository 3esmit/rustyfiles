//! The pulse of a setting's row after a click on a search result in Settings (what to draw when, and for how long).

/// How many times the picked setting's row pulses, and how long one pulse takes (soft in, soft out).
pub(crate) const FIND_PULSES: u32 = 3;
pub(crate) const FIND_PULSE_MS: u64 = 650;
/// With animations off the row is marked once and steadily for this long.
pub(crate) const FIND_STEADY_MS: u64 = 1500;
/// How strongly the accent colour tints the row at the top of a pulse (and in the steady mark).
pub(crate) const FIND_PEAK: f32 = 0.30;

/// How long the mark of a picked setting lasts: all the pulses, or the one steady mark when animations are off.
pub(crate) fn find_mark_for(animated: bool) -> std::time::Duration {
    std::time::Duration::from_millis(if animated { FIND_PULSE_MS * FIND_PULSES as u64 + 50 } else { FIND_STEADY_MS })
}

/// The accent wash's strength at `t` (0..1) of the whole run: `FIND_PULSES` waves of `sin^2` (smooth at both ends, so the row fades
/// in and out and never flickers), 0 before the start and from the end on. Pure.
pub(crate) fn pulse_opacity(t: f32) -> f32 {
    if !(0.0..1.0).contains(&t) {
        return 0.0;
    }
    let phase = (t * FIND_PULSES as f32).fract();
    FIND_PEAK * (std::f32::consts::PI * phase).sin().powi(2)
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wash_is_off_at_both_ends_and_peaks_three_times() {
        assert_eq!(pulse_opacity(0.0), 0.0);
        assert_eq!(pulse_opacity(-0.1), 0.0);
        assert_eq!(pulse_opacity(1.0), 0.0, "ended: nothing is left");
        assert_eq!(pulse_opacity(7.0), 0.0);
        // the middle of each third is the top of a pulse; the joins between them are the bottoms
        for k in 0..FIND_PULSES {
            let top = (k as f32 + 0.5) / FIND_PULSES as f32;
            assert!((pulse_opacity(top) - FIND_PEAK).abs() < 1e-4, "pulse {k}");
            let bottom = (k as f32 + 1.0) / FIND_PULSES as f32;
            assert!(pulse_opacity(bottom - 1e-4) < 0.001, "between pulses {k}");
        }
        let samples: Vec<f32> = (0..300).map(|i| pulse_opacity(i as f32 / 300.0)).collect();
        let peaks = samples.windows(3).filter(|w| w[1] > w[0] && w[1] >= w[2] && w[1] > FIND_PEAK * 0.9).count();
        assert_eq!(peaks, FIND_PULSES as usize);
        assert!(samples.iter().all(|o| (0.0..=FIND_PEAK + 1e-6).contains(o)));
    }

    #[test]
    fn the_fade_is_smooth() {
        let mut last = pulse_opacity(0.0);
        for i in 1..=1000 {
            let o = pulse_opacity(i as f32 / 1000.0);
            assert!((o - last).abs() < 0.01, "a jump at {i}: {last} -> {o}");
            last = o;
        }
    }

    #[test]
    fn the_mark_lasts_for_the_pulses_or_one_steady_moment() {
        let animated = find_mark_for(true);
        assert!(animated >= std::time::Duration::from_millis(FIND_PULSE_MS * FIND_PULSES as u64), "the timer must not cut the last pulse");
        assert!(animated <= std::time::Duration::from_millis(2100));
        assert_eq!(find_mark_for(false), std::time::Duration::from_millis(1500));
    }
}
