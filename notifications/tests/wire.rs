use ancs_wire::{Error, Event, Notification, Reply, Request};

#[test]
fn source_has_exactly_eight_bytes() {
    let b = [1, 0x12, 6, 9, 0x78, 0x56, 0x34, 0x12];
    assert_eq!(
        Notification::try_from(&b[..]),
        Ok(Notification {
            event: Event::Modified,
            flags: 0x12,
            category: 6,
            category_count: 9,
            uid: 0x12345678
        })
    );
    for len in [0, 1, 7, 9, 100] {
        assert_eq!(
            Notification::try_from(vec![0; len].as_slice()),
            Err(Error::InvalidSize)
        );
    }
    assert_eq!(
        Notification::try_from(&[4; 8][..]),
        Err(Error::UnknownEvent(4))
    );
}

fn tuple(b: &mut Vec<u8>, id: u8, value: &str) {
    b.push(id);
    b.extend((value.len() as u16).to_le_bytes());
    b.extend(value.as_bytes());
}

#[test]
fn notification_all_split_points_and_unicode() {
    let mut b = vec![0, 4, 3, 2, 1];
    tuple(&mut b, 0, "org.test");
    tuple(&mut b, 1, "Привет");
    tuple(&mut b, 3, "🙂 雪");
    for split in 0..b.len() {
        let mut r = Request::notification(0x01020304);
        assert_eq!(r.command(), [0, 4, 3, 2, 1, 0, 1, 0, 1, 3, 0, 16]);
        assert_eq!(r.push(&b[..split]), Ok(None));
        assert_eq!(
            r.push(&b[split..]),
            Ok(Some(Reply::Notification {
                uid: 0x01020304,
                app_id: "org.test".into(),
                title: "Привет".into(),
                message: "🙂 雪".into()
            }))
        );
        assert_eq!(r.push(&[]), Err(Error::Closed));
    }
}

#[test]
fn app_display_name_one_byte_at_a_time() {
    let mut r = Request::application("org.test").unwrap();
    assert_eq!(r.command(), b"\x01org.test\0\0");
    let mut b = b"\x01org.test\0".to_vec();
    tuple(&mut b, 0, "Почта");
    for &byte in &b[..b.len() - 1] {
        assert_eq!(r.push(&[byte]), Ok(None));
    }
    assert_eq!(
        r.push(&b[b.len() - 1..]),
        Ok(Some(Reply::Application {
            app_id: "org.test".into(),
            display_name: "Почта".into()
        }))
    );
    for id in ["", "app\0id", &"x".repeat(513)] {
        assert!(matches!(Request::application(id), Err(Error::InvalidAppId)));
    }
}

#[test]
fn limits_and_missing_values() {
    for len in [0, 1] {
        let mut b = vec![0; 5];
        tuple(&mut b, 0, &"i".repeat(512 * len));
        tuple(&mut b, 1, &"a".repeat(256 * len));
        tuple(&mut b, 3, &"б".repeat(2048 * len));
        assert!(Request::notification(0).push(&b).unwrap().is_some());
    }
}

#[test]
fn rejects_malformed_and_closes() {
    for (bytes, err) in [
        (vec![1], Error::UnexpectedHeader),
        (vec![0, 1], Error::UnexpectedHeader),
        (vec![0, 0, 0, 0, 0, 3], Error::UnexpectedAttribute),
        (vec![0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1], Error::TooLong),
        (
            vec![0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0xc3],
            Error::InvalidUtf8,
        ),
        (
            vec![0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 3, 0, 0, 99],
            Error::TrailingBytes,
        ),
        (vec![0; 5000], Error::TooLong),
    ] {
        let mut r = Request::notification(0);
        assert_eq!(r.push(&bytes), Err(err));
        assert_eq!(r.push(&[]), Err(Error::Closed));
    }
}
