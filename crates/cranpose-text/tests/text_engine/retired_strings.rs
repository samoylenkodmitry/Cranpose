use cranpose_text::{AnnotatedString, HashedPlainStr, Retired};

#[test]
fn changing_labels_leave_an_older_frame_readable() {
    let mut retired = Retired::new(3);
    let shown = AnnotatedString::from("42.01");
    retired.retire_text(shown.clone());
    retired.retire_text(AnnotatedString::from("unused"));

    let owned = retired.plain_owned(String::from("12.50"));
    assert_eq!(owned, AnnotatedString::from("12.50"));
    retired.retire_text(owned);
    let text = "温度 18 °C";
    let borrowed = retired.plain_hashed(HashedPlainStr::new(text));
    assert_eq!(borrowed.text(), text);
    assert_eq!(
        borrowed.render_hash(),
        AnnotatedString::from(text).render_hash()
    );
    assert_eq!(shown.text(), "42.01");
}
