use cranpose_services::DayOfWeek;

#[test]
fn a_day_keeps_its_iso_number_and_its_calendar_number() {
    for number in 1..=7 {
        let day = DayOfWeek::from_iso_day_number(number).expect("a day");
        assert_eq!(day.iso_day_number(), number);
    }
    for number in [0, 8, u8::MAX] {
        assert_eq!(DayOfWeek::from_iso_day_number(number), None);
    }
    let from_sunday: Vec<_> = (1..=7).map(DayOfWeek::from_calendar_number).collect();
    assert_eq!(
        from_sunday,
        [
            Some(DayOfWeek::Sunday),
            Some(DayOfWeek::Monday),
            Some(DayOfWeek::Tuesday),
            Some(DayOfWeek::Wednesday),
            Some(DayOfWeek::Thursday),
            Some(DayOfWeek::Friday),
            Some(DayOfWeek::Saturday),
        ]
    );
    for number in [i32::MIN, -1, 0, 8, i32::MAX] {
        assert_eq!(DayOfWeek::from_calendar_number(number), None, "{number}");
    }
}

#[test]
fn a_region_names_the_first_day_of_its_weeks() {
    for (region, day) in [
        ("DE", DayOfWeek::Monday),
        ("US", DayOfWeek::Sunday),
        ("us", DayOfWeek::Sunday),
        ("EG", DayOfWeek::Saturday),
        ("MV", DayOfWeek::Friday),
        ("", DayOfWeek::Monday),
        ("ZZ", DayOfWeek::Monday),
    ] {
        assert_eq!(DayOfWeek::first_in_region(region), day, "{region}");
    }
}
