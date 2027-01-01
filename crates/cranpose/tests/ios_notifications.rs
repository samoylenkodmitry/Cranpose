use cranpose::ios::{notification_link, notification_request};
use cranpose_services::NotifyRequest;

#[test]
fn a_delivered_link_belongs_to_the_content_even_when_the_id_is_reused() {
    let local = || NotifyRequest::new("shared", "Update", "Message");
    let first = notification_request(&local().with_deeplink("demo://topic/1"));
    let next = notification_request(&local().with_deeplink("demo://topic/2"));
    let plain = notification_request(&local());

    assert_eq!(notification_link(&plain), None);
    assert_eq!(notification_link(&first).as_deref(), Some("demo://topic/1"));
    assert_eq!(notification_link(&next).as_deref(), Some("demo://topic/2"));
    assert_eq!(notification_link(&first).as_deref(), Some("demo://topic/1"));
}

#[test]
fn the_host_can_read_the_link_from_the_copy_kept_by_user_notifications() {
    use objc2_foundation::NSString;
    use objc2_user_notifications::UNNotificationRequest;

    let content = notification_request(
        &NotifyRequest::new("original", "Update", "Message").with_deeplink("demo://topic/42"),
    )
    .content();
    let restored = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str("restored"),
        &content,
        None,
    );
    assert_eq!(
        notification_link(&restored).as_deref(),
        Some("demo://topic/42")
    );
}
