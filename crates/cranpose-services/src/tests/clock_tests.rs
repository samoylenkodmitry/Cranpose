use std::sync::{Arc, Mutex};

use super::{
    ClockProvider, LocalTimeResolution, clear_platform_clock, format_utc_offset,
    local_utc_offset_secs, local_utc_offset_secs_now, resolve_local_time, set_platform_clock,
    tzif::{civil_to_unix_secs, parse_posix_tz_offset, parse_tzif_offset},
    utc_to_local_secs,
};
use crate::{HostController, PlatformDirectories, clear_host_controller, set_host_controller};

static CLOCK_TEST_LOCK: Mutex<()> = Mutex::new(());

struct DstTestClock {
    now_ms: u64,
    // Simulates America/New_York around 2026 DST transitions:
    // Spring forward: 2026-03-08 07:00 UTC (02:00 EST -> 03:00 EDT)
    // Fall back:      2026-11-01 06:00 UTC (02:00 EDT -> 01:00 EST)
    spring_utc: i64,
    fall_utc: i64,
}

impl ClockProvider for DstTestClock {
    fn unix_time_ms(&self) -> u64 {
        self.now_ms
    }

    fn monotonic_nanos(&self) -> u64 {
        0
    }

    fn local_utc_offset_secs(&self, unix_secs: i64) -> Option<i32> {
        if unix_secs >= self.spring_utc && unix_secs < self.fall_utc {
            Some(-4 * 3600)
        } else {
            Some(-5 * 3600)
        }
    }
}

struct OffsetHost(i32);

impl HostController for OffsetHost {
    fn set_keep_screen_on(&self, _enabled: bool) {}
    fn platform_directories(&self) -> Option<PlatformDirectories> {
        None
    }
    fn exit(&self) {}
    fn background(&self) {}
    fn local_utc_offset_secs(&self, _unix_secs: i64) -> Option<i32> {
        Some(self.0)
    }
}

#[test]
fn resolve_local_time_handles_exact_ambiguous_and_skipped_dst_instants() {
    let _guard = CLOCK_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let spring_utc = civil_to_unix_secs(2026, 3, 8, 7, 0, 0).expect("spring");
    let fall_utc = civil_to_unix_secs(2026, 11, 1, 6, 0, 0).expect("fall");
    set_platform_clock(Arc::new(DstTestClock {
        now_ms: u64::try_from(spring_utc + 3600).expect("pos") * 1000,
        spring_utc,
        fall_utc,
    }));

    // Current offset reports EDT (-4h).
    assert_eq!(local_utc_offset_secs_now(), -4 * 3600);

    // Winter exact: 2026-01-15 12:00 EST -> 17:00 UTC.
    let winter_local = civil_to_unix_secs(2026, 1, 15, 12, 0, 0).expect("winter");
    let winter_utc = civil_to_unix_secs(2026, 1, 15, 17, 0, 0).expect("winter utc");
    assert_eq!(
        resolve_local_time(winter_local),
        LocalTimeResolution::Exact(winter_utc)
    );
    assert_eq!(utc_to_local_secs(winter_utc), winter_local);

    // Spring-forward skipped wall time: 2026-03-08 02:30 never exists -> shifts to 07:30 UTC (03:30 EDT).
    let skipped_local = civil_to_unix_secs(2026, 3, 8, 2, 30, 0).expect("skipped");
    let adjusted_utc = civil_to_unix_secs(2026, 3, 8, 7, 30, 0).expect("adjusted");
    assert_eq!(
        resolve_local_time(skipped_local),
        LocalTimeResolution::Skipped {
            adjusted: adjusted_utc
        }
    );
    assert_eq!(resolve_local_time(skipped_local).unix_secs(), adjusted_utc);

    // Fall-back ambiguous wall time: 2026-11-01 01:30 occurs at 05:30 UTC (EDT) and 06:30 UTC (EST).
    let ambig_local = civil_to_unix_secs(2026, 11, 1, 1, 30, 0).expect("ambig");
    let earlier_utc = civil_to_unix_secs(2026, 11, 1, 5, 30, 0).expect("earlier");
    let later_utc = civil_to_unix_secs(2026, 11, 1, 6, 30, 0).expect("later");
    assert_eq!(
        resolve_local_time(ambig_local),
        LocalTimeResolution::Ambiguous {
            earlier: earlier_utc,
            later: later_utc
        }
    );
    assert_eq!(resolve_local_time(ambig_local).unix_secs(), earlier_utc);

    clear_platform_clock();
}

#[test]
fn host_controller_supplies_offset_when_clock_provider_is_unset() {
    let _guard = CLOCK_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    clear_platform_clock();
    set_host_controller(Arc::new(OffsetHost(5 * 3600 + 30 * 60)));

    let utc = civil_to_unix_secs(2026, 6, 1, 10, 0, 0).expect("utc");
    assert_eq!(local_utc_offset_secs(utc), 19_800);
    assert_eq!(utc_to_local_secs(utc), utc + 19_800);

    clear_host_controller();
}

#[test]
fn platform_offset_is_bounded_and_consistent_with_roundtrip() {
    let _guard = CLOCK_TEST_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    clear_platform_clock();
    clear_host_controller();

    let utc = civil_to_unix_secs(2026, 6, 15, 12, 0, 0).expect("utc");
    let offset = local_utc_offset_secs(utc);
    assert!(
        (-12 * 3600..=14 * 3600).contains(&offset),
        "unexpected platform UTC offset: {offset}"
    );
    assert_eq!(utc_to_local_secs(utc), utc + i64::from(offset));
}

#[test]
fn format_utc_offset_renders_standard_labels() {
    assert_eq!(format_utc_offset(0), "UTC");
    assert_eq!(format_utc_offset(7200), "UTC+02:00");
    assert_eq!(format_utc_offset(-18_000), "UTC-05:00");
    assert_eq!(format_utc_offset(19_800), "UTC+05:30");
    assert_eq!(format_utc_offset(-12_600), "UTC-03:30");
    assert_eq!(format_utc_offset(1172), "UTC+00:19:32");
}

#[test]
fn posix_tz_evaluator_covers_fixed_northern_and_southern_dst_zones() {
    let jan = civil_to_unix_secs(2026, 1, 15, 12, 0, 0).expect("jan");
    let jul = civil_to_unix_secs(2026, 7, 15, 12, 0, 0).expect("jul");

    assert_eq!(parse_posix_tz_offset("<+0530>-5:30", jan), Some(19_800));
    assert_eq!(parse_posix_tz_offset("NPT-5:45", jan), Some(20_700));
    assert_eq!(parse_posix_tz_offset("<+03>-3", jul), Some(10_800));

    // Northern hemisphere (Central European Time: UTC+1 winter, UTC+2 summer).
    let cet = "CET-1CEST,M3.5.0,M10.5.0/3";
    assert_eq!(parse_posix_tz_offset(cet, jan), Some(3600));
    assert_eq!(parse_posix_tz_offset(cet, jul), Some(7200));

    // Southern hemisphere (Sydney: UTC+11 Jan summer, UTC+10 Jul winter).
    let syd = "AEST-10AEDT,M10.1.0,M4.1.0/3";
    assert_eq!(parse_posix_tz_offset(syd, jan), Some(11 * 3600));
    assert_eq!(parse_posix_tz_offset(syd, jul), Some(10 * 3600));
}

#[test]
fn tzif_v2_parser_reads_transitions_and_posix_footer() {
    let t_summer = civil_to_unix_secs(2025, 3, 30, 1, 0, 0).expect("summer");
    let t_winter = civil_to_unix_secs(2025, 10, 26, 1, 0, 0).expect("winter");
    let data = build_tzif_v2(
        &[(t_summer, 1), (t_winter, 0)],
        &[(3600, false), (7200, true)],
        "CET-1CEST,M3.5.0,M10.5.0/3",
    );

    assert_eq!(parse_tzif_offset(&data, t_summer - 60), Some(3600));
    assert_eq!(parse_tzif_offset(&data, t_summer + 60), Some(7200));
    assert_eq!(parse_tzif_offset(&data, t_winter + 60), Some(3600));

    // Future date past the last explicit transition uses the TZif POSIX footer.
    let future_summer = civil_to_unix_secs(2027, 7, 1, 12, 0, 0).expect("future");
    assert_eq!(parse_tzif_offset(&data, future_summer), Some(7200));
}

fn build_tzif_v2(transitions: &[(i64, u8)], types: &[(i32, bool)], footer: &str) -> Vec<u8> {
    let mut out = Vec::new();
    // Minimal v1 header (0 transitions, 1 type, 1 char) + body.
    out.extend_from_slice(b"TZif2");
    out.extend_from_slice(&[0u8; 15]);
    for count in [0u32, 0, 0, 0, 1, 1] {
        out.extend_from_slice(&count.to_be_bytes());
    }
    out.extend_from_slice(&types[0].0.to_be_bytes());
    out.push(u8::from(types[0].1));
    out.push(0);
    out.push(0);

    // v2 header + 64-bit transition table.
    out.extend_from_slice(b"TZif2");
    out.extend_from_slice(&[0u8; 15]);
    let time_cnt = u32::try_from(transitions.len()).expect("time_cnt");
    let type_cnt = u32::try_from(types.len()).expect("type_cnt");
    for count in [0u32, 0, 0, time_cnt, type_cnt, 1] {
        out.extend_from_slice(&count.to_be_bytes());
    }
    for &(ts, _) in transitions {
        out.extend_from_slice(&ts.to_be_bytes());
    }
    for &(_, idx) in transitions {
        out.push(idx);
    }
    for &(offset, is_dst) in types {
        out.extend_from_slice(&offset.to_be_bytes());
        out.push(u8::from(is_dst));
        out.push(0);
    }
    out.push(0);
    out.push(b'\n');
    out.extend_from_slice(footer.as_bytes());
    out.push(b'\n');
    out
}
