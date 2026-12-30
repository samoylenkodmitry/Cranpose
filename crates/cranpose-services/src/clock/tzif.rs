// Pure-Rust RFC 8536 TZif (v1/v2/v3) and POSIX TZ string evaluator.

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
const TZIF_MAGIC: &[u8; 4] = b"TZif";
#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
const TZIF_HEADER_LEN: usize = 44;
#[cfg(any(
    test,
    target_os = "windows",
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
const SECONDS_PER_DAY: i64 = 86_400;

#[cfg(any(test, target_os = "windows"))]
pub(super) fn civil_to_unix_secs(
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
) -> Option<i64> {
    let days = civil_to_unix_days(year, month, day)?;
    days.checked_mul(SECONDS_PER_DAY)?
        .checked_add(hour.checked_mul(3600)?)?
        .checked_add(minute.checked_mul(60)?)?
        .checked_add(second)
}

#[cfg(any(
    test,
    target_os = "windows",
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn civil_to_unix_days(year: i64, month: i64, day: i64) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era.checked_mul(146_097)?.checked_add(doe - 719_468)
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn unix_days_to_year(days: i64) -> i64 {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    y + i64::from(month <= 2)
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
#[expect(
    clippy::disallowed_methods,
    reason = "Unix timezone resolution reads the TZ environment variable"
)]
pub(super) fn resolve_unix_tz_offset(unix_secs: i64) -> Option<i32> {
    if let Ok(tz) = std::env::var("TZ") {
        let trimmed = tz.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("UTC")
            || trimmed.eq_ignore_ascii_case("GMT")
            || trimmed == "UTC0"
            || trimmed == "GMT0"
        {
            return Some(0);
        }
        let path_spec = trimmed.strip_prefix(':').unwrap_or(trimmed);
        if let Some(offset) = load_zoneinfo_file(path_spec, unix_secs) {
            return Some(offset);
        }
        return parse_posix_tz_offset(trimmed, unix_secs);
    }
    let data = std::fs::read("/etc/localtime").ok()?;
    parse_tzif_offset(&data, unix_secs)
}

#[cfg(all(unix, not(target_vendor = "apple"), not(target_os = "android")))]
fn load_zoneinfo_file(spec: &str, unix_secs: i64) -> Option<i32> {
    let path = std::path::Path::new(spec);
    if path.is_absolute() {
        let data = std::fs::read(path).ok()?;
        return parse_tzif_offset(&data, unix_secs);
    }
    if spec.contains("..") {
        return None;
    }
    for root in ["/usr/share/zoneinfo", "/usr/lib/zoneinfo", "/etc/zoneinfo"] {
        let candidate = std::path::Path::new(root).join(spec);
        if let Ok(data) = std::fs::read(candidate) {
            return parse_tzif_offset(&data, unix_secs);
        }
    }
    None
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
struct TzifHeader {
    version: u8,
    isut_cnt: usize,
    isstd_cnt: usize,
    leap_cnt: usize,
    time_cnt: usize,
    type_cnt: usize,
    char_cnt: usize,
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_header(data: &[u8]) -> Option<TzifHeader> {
    if data.len() < TZIF_HEADER_LEN || &data[..4] != TZIF_MAGIC {
        return None;
    }
    let u32_at = |offset: usize| -> Option<usize> {
        let bytes: [u8; 4] = data.get(offset..offset + 4)?.try_into().ok()?;
        usize::try_from(u32::from_be_bytes(bytes)).ok()
    };
    Some(TzifHeader {
        version: data[4],
        isut_cnt: u32_at(20)?,
        isstd_cnt: u32_at(24)?,
        leap_cnt: u32_at(28)?,
        time_cnt: u32_at(32)?,
        type_cnt: u32_at(36)?,
        char_cnt: u32_at(40)?,
    })
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn body_len(header: &TzifHeader, time_bytes: usize) -> Option<usize> {
    let leap_entry = time_bytes + 4;
    let transitions = header.time_cnt.checked_mul(time_bytes)?;
    let indices = header.time_cnt;
    let types = header.type_cnt.checked_mul(6)?;
    let leaps = header.leap_cnt.checked_mul(leap_entry)?;
    transitions
        .checked_add(indices)?
        .checked_add(types)?
        .checked_add(header.char_cnt)?
        .checked_add(leaps)?
        .checked_add(header.isstd_cnt)?
        .checked_add(header.isut_cnt)
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
pub(super) fn parse_tzif_offset(data: &[u8], unix_secs: i64) -> Option<i32> {
    let v1 = parse_header(data)?;
    let v1_body = body_len(&v1, 4)?;
    let v2_start = TZIF_HEADER_LEN.checked_add(v1_body)?;
    if matches!(v1.version, b'2' | b'3') && data.len() > v2_start {
        let v2_slice = &data[v2_start..];
        let v2 = parse_header(v2_slice)?;
        let v2_body = body_len(&v2, 8)?;
        let footer_start = TZIF_HEADER_LEN.checked_add(v2_body)?;
        let footer = v2_slice
            .get(footer_start..)
            .and_then(|raw| std::str::from_utf8(raw).ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return eval_tzif_block(&v2_slice[TZIF_HEADER_LEN..], &v2, 8, unix_secs, footer);
    }
    eval_tzif_block(&data[TZIF_HEADER_LEN..], &v1, 4, unix_secs, None)
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn read_tzif_time(body: &[u8], time_bytes: usize, index: usize) -> Option<i64> {
    let start = index * time_bytes;
    if time_bytes == 8 {
        let bytes: [u8; 8] = body.get(start..start + 8)?.try_into().ok()?;
        Some(i64::from_be_bytes(bytes))
    } else {
        let bytes: [u8; 4] = body.get(start..start + 4)?.try_into().ok()?;
        Some(i64::from(i32::from_be_bytes(bytes)))
    }
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn read_tzif_offset(body: &[u8], idx_end: usize, type_idx: usize) -> Option<i32> {
    let start = idx_end + type_idx * 6;
    let bytes: [u8; 4] = body.get(start..start + 4)?.try_into().ok()?;
    Some(i32::from_be_bytes(bytes))
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn find_tzif_transition(
    body: &[u8],
    time_cnt: usize,
    time_bytes: usize,
    unix_secs: i64,
) -> Option<usize> {
    let mut lo = 0usize;
    let mut hi = time_cnt;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if read_tzif_time(body, time_bytes, mid)? <= unix_secs {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    Some(lo)
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn eval_tzif_block(
    body: &[u8],
    header: &TzifHeader,
    time_bytes: usize,
    unix_secs: i64,
    footer: Option<&str>,
) -> Option<i32> {
    if header.type_cnt == 0 {
        return footer.and_then(|tz| parse_posix_tz_offset(tz, unix_secs));
    }
    let trans_end = header.time_cnt.checked_mul(time_bytes)?;
    let idx_end = trans_end.checked_add(header.time_cnt)?;
    let types_end = idx_end.checked_add(header.type_cnt.checked_mul(6)?)?;
    if body.len() < types_end {
        return None;
    }
    if header.time_cnt == 0 {
        return footer
            .and_then(|tz| parse_posix_tz_offset(tz, unix_secs))
            .or_else(|| read_tzif_offset(body, idx_end, 0));
    }
    let last_t = read_tzif_time(body, time_bytes, header.time_cnt - 1)?;
    if unix_secs >= last_t
        && let Some(offset) = footer.and_then(|tz| parse_posix_tz_offset(tz, unix_secs))
    {
        return Some(offset);
    }
    let pos = find_tzif_transition(body, header.time_cnt, time_bytes, unix_secs)?;
    let type_idx = if pos == 0 {
        0
    } else {
        usize::from(*body.get(trans_end + pos - 1)?)
    };
    (type_idx < header.type_cnt)
        .then(|| read_tzif_offset(body, idx_end, type_idx))
        .flatten()
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
enum DstRuleDate {
    JulianNoLeap(i64),
    JulianZeroBased(i64),
    MonthWeekDay { month: i64, week: i64, weekday: i64 },
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
struct DstTransitionRule {
    date: DstRuleDate,
    secs_in_day: i64,
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_dst_offset(rest: &str, std_east: i32) -> Option<(i32, &str)> {
    let rest = skip_tz_name(rest)?;
    if rest.is_empty() || rest.starts_with(',') {
        return Some((std_east.checked_add(3600)?, rest));
    }
    let (dst_west, tail) = parse_posix_offset(rest)?;
    Some((dst_west.checked_neg()?, tail))
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
pub(super) fn parse_posix_tz_offset(spec: &str, unix_secs: i64) -> Option<i32> {
    let rest = skip_tz_name(spec.trim())?;
    let (std_west, rest) = parse_posix_offset(rest)?;
    let std_east = std_west.checked_neg()?;
    if rest.is_empty() {
        return Some(std_east);
    }
    let (dst_east, rest) = parse_dst_offset(rest, std_east)?;
    let (start_str, end_str) = rest.strip_prefix(',')?.split_once(',')?;
    let start_rule = parse_dst_rule(start_str)?;
    let end_rule = parse_dst_rule(end_str)?;

    let approx_year = unix_days_to_year(unix_secs.div_euclid(SECONDS_PER_DAY));
    let start_utc = transition_utc_secs(approx_year, &start_rule, std_east)?;
    let end_utc = transition_utc_secs(approx_year, &end_rule, dst_east)?;
    let in_dst = if start_utc < end_utc {
        unix_secs >= start_utc && unix_secs < end_utc
    } else {
        // Southern hemisphere: DST spans the year boundary.
        unix_secs >= start_utc || unix_secs < end_utc
    };
    Some(if in_dst { dst_east } else { std_east })
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn skip_tz_name(input: &str) -> Option<&str> {
    if let Some(after_lt) = input.strip_prefix('<') {
        let end = after_lt.find('>')?;
        return after_lt.get(end + 1..);
    }
    let len = input.bytes().take_while(u8::is_ascii_alphabetic).count();
    (len >= 3).then(|| input.get(len..)).flatten()
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_posix_offset(input: &str) -> Option<(i32, &str)> {
    let (sign, rest) = if let Some(r) = input.strip_prefix('-') {
        (-1i32, r)
    } else if let Some(r) = input.strip_prefix('+') {
        (1i32, r)
    } else {
        (1i32, input)
    };
    let (hours, rest) = parse_uint_prefix(rest)?;
    let (minutes, rest) = match rest.strip_prefix(':') {
        Some(after) => parse_uint_prefix(after)?,
        None => (0, rest),
    };
    let (seconds, rest) = match rest.strip_prefix(':') {
        Some(after) => parse_uint_prefix(after)?,
        None => (0, rest),
    };
    let total = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?;
    Some((total.checked_mul(sign)?, rest))
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_uint_prefix(input: &str) -> Option<(i32, &str)> {
    let digits = input.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let (head, tail) = input.split_at_checked(digits)?;
    let value = head.parse::<i32>().ok()?;
    Some((value, tail))
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_mwd_rule(rest: &str) -> Option<DstRuleDate> {
    let mut parts = rest.split('.');
    let month = parts.next()?.parse::<i64>().ok()?;
    let week = parts.next()?.parse::<i64>().ok()?;
    let weekday = parts.next()?.parse::<i64>().ok()?;
    let valid = (1..=12).contains(&month)
        && (1..=5).contains(&week)
        && (0..=6).contains(&weekday)
        && parts.next().is_none();
    valid.then_some(DstRuleDate::MonthWeekDay {
        month,
        week,
        weekday,
    })
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_dst_date(date_part: &str) -> Option<DstRuleDate> {
    if let Some(rest) = date_part.strip_prefix('M') {
        return parse_mwd_rule(rest);
    }
    if let Some(rest) = date_part.strip_prefix('J') {
        let day = rest.parse::<i64>().ok()?;
        return (1..=365)
            .contains(&day)
            .then_some(DstRuleDate::JulianNoLeap(day));
    }
    let day = date_part.parse::<i64>().ok()?;
    (0..=365)
        .contains(&day)
        .then_some(DstRuleDate::JulianZeroBased(day))
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn parse_dst_rule(input: &str) -> Option<DstTransitionRule> {
    let (date_part, time_part) = match input.split_once('/') {
        Some((d, t)) => (d, Some(t)),
        None => (input, None),
    };
    let date = parse_dst_date(date_part)?;
    let secs_in_day = match time_part {
        Some(t) => {
            let (secs, tail) = parse_posix_offset(t)?;
            tail.is_empty().then_some(i64::from(secs))?
        }
        None => 2 * 3600,
    };
    Some(DstTransitionRule { date, secs_in_day })
}

#[cfg(any(
    test,
    all(unix, not(target_vendor = "apple"), not(target_os = "android"))
))]
fn transition_utc_secs(year: i64, rule: &DstTransitionRule, prior_east_secs: i32) -> Option<i64> {
    let day_start = match rule.date {
        DstRuleDate::JulianZeroBased(day) => civil_to_unix_days(year, 1, 1)?.checked_add(day)?,
        DstRuleDate::JulianNoLeap(day) => {
            let offset = if is_leap_year(year) && day >= 60 {
                day
            } else {
                day - 1
            };
            civil_to_unix_days(year, 1, 1)?.checked_add(offset)?
        }
        DstRuleDate::MonthWeekDay {
            month,
            week,
            weekday,
        } => {
            let first_day = civil_to_unix_days(year, month, 1)?;
            // 1970-01-01 was Thursday (4); Sunday is 0.
            let first_wd = (first_day + 4).rem_euclid(7);
            let delta = (weekday - first_wd).rem_euclid(7);
            let mut dom = 1 + delta + (week - 1) * 7;
            let max_dom = days_in_month(year, month);
            if dom > max_dom {
                dom -= 7;
            }
            first_day.checked_add(dom - 1)?
        }
    };
    let local_secs = day_start
        .checked_mul(SECONDS_PER_DAY)?
        .checked_add(rule.secs_in_day)?;
    local_secs.checked_sub(i64::from(prior_east_secs))
}
