use super::parse_contacts_payload;

#[test]
fn android_contacts_payload_groups_phones_by_id_and_splits_names() {
    let raw = "10\tAda Lovelace\t+44 20 7946 0123\n\
               10\tAda Lovelace\t+44 7700 900123\n\
               10\tAda Lovelace\t+44 20 7946 0123\n\
               11\tCher\t+1 555 0100\n\
               \tMissingId\t+1 555 0101\n";
    let parsed = parse_contacts_payload(raw);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[0].id, "10");
    assert_eq!(parsed[0].first_name, "Ada");
    assert_eq!(parsed[0].last_name, "Lovelace");
    assert_eq!(
        parsed[0].phones,
        vec!["+44 20 7946 0123", "+44 7700 900123"]
    );
    assert_eq!(parsed[1].id, "11");
    assert_eq!(parsed[1].first_name, "Cher");
    assert_eq!(parsed[1].last_name, "");
    assert_eq!(parsed[1].phones, vec!["+1 555 0100"]);
}
