//! Integration tests for Laravel validation rules, HTTP responses, and mail attachments.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use laravel::Application;
use laravel::http::UploadedFile;
use laravel::http::client::Attachment;
use laravel::routing::Router;
use laravel::testing::MakesHttpRequests;
use laravel::validation::Valid;
use laravel_rust_vobject::{
    AdapterError, Charset, Document, DocumentLaravelExt, Limits, ReadOptions, Reader, VObjectFormat,
    VObjectRule, ValidateOptions, ical_attachment, ical_download, ical_response, jcal_response,
    jcard_response, vcard_attachment, vcard_download, vcard_response, xcal_response, xcard_response,
};

const VALID_ICS: &str = "\
BEGIN:VCALENDAR\r\n\
VERSION:2.0\r\n\
PRODID:-//Example//AdapterTest//EN\r\n\
BEGIN:VEVENT\r\n\
UID:evt-1@example.test\r\n\
DTSTAMP:20260101T000000Z\r\n\
DTSTART:20260110T090000Z\r\n\
DTEND:20260110T100000Z\r\n\
SUMMARY:Team Review\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

const VALID_VCF: &str = "\
BEGIN:VCARD\r\n\
VERSION:4.0\r\n\
UID:urn:uuid:11111111-2222-4333-8444-555555555555\r\n\
FN:Jane Van Placeholder\r\n\
EMAIL:jane@example.test\r\n\
END:VCARD\r\n";

fn tight_limits() -> Limits {
    let mut l = Limits::strict();
    l.max_input_bytes = 64;
    l
}

#[laravel::input]
#[validate(anyone)]
struct CalendarUpload {
    #[validate(required, VObjectRule::icalendar())]
    calendar: UploadedFile,
}

#[laravel::input]
#[validate(anyone)]
struct ContactUpload {
    #[validate(
        required,
        VObjectRule::vcard().with_validate_options(ValidateOptions::PROFILE_CARDDAV)
    )]
    contact: UploadedFile,
}

#[laravel::input]
#[validate(anyone)]
struct TightCalendarUpload {
    #[validate(required, VObjectRule::icalendar().with_limits(tight_limits()))]
    calendar: UploadedFile,
}

#[laravel::input]
#[validate(anyone)]
struct XmlCalendarPayload {
    #[validate(required, VObjectRule::icalendar().format(VObjectFormat::Xml))]
    payload: String,
}

#[laravel::input]
#[validate(anyone)]
struct CustomMessageUpload {
    #[validate(
        required,
        VObjectRule::icalendar().with_message("The :attribute upload is not a valid calendar.")
    )]
    calendar: UploadedFile,
}

async fn upload_calendar(Valid(form): Valid<CalendarUpload>) -> String {
    format!("ok:{}", form.calendar.client_name())
}

async fn upload_contact(Valid(form): Valid<ContactUpload>) -> String {
    format!("ok:{}", form.contact.client_name())
}

async fn upload_tight(Valid(form): Valid<TightCalendarUpload>) -> String {
    format!("ok:{}", form.calendar.client_name())
}

async fn upload_xml(Valid(_form): Valid<XmlCalendarPayload>) -> &'static str {
    "ok:xml"
}

async fn upload_custom(Valid(form): Valid<CustomMessageUpload>) -> String {
    format!("ok:{}", form.calendar.client_name())
}

fn build_app() -> Application {
    Application::configure()
        .with_env("APP_ENV", "testing")
        .with_env("APP_KEY", "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
        .with_routing(|routing, _| {
            routing.web(|route: &mut Router| {
                route.post("/calendar", upload_calendar);
                route.post("/contact", upload_contact);
                route.post("/tight", upload_tight);
                route.post("/xml", upload_xml);
                route.post("/custom", upload_custom);
            });
        })
        .create()
}

#[tokio::test]
async fn rule_accepts_valid_ics_and_vcf_uploads() {
    let app = build_app();

    app.post("/calendar")
        .header("accept", "application/json")
        .attach(
            "calendar",
            Attachment::from_data(VALID_ICS.as_bytes().to_vec(), "event.ics"),
        )
        .await
        .assert_ok()
        .assert_see("ok:event.ics");

    app.post("/contact")
        .header("accept", "application/json")
        .attach(
            "contact",
            Attachment::from_data(VALID_VCF.as_bytes().to_vec(), "contact.vcf"),
        )
        .await
        .assert_ok()
        .assert_see("ok:contact.vcf");
}

#[tokio::test]
async fn rule_rejects_wrong_kind_malformed_and_profile_violations() {
    let app = build_app();

    // vCard uploaded to an iCalendar endpoint fails with 422.
    app.post("/calendar")
        .header("accept", "application/json")
        .attach(
            "calendar",
            Attachment::from_data(VALID_VCF.as_bytes().to_vec(), "wrong.ics"),
        )
        .await
        .assert_unprocessable();

    // Malformed payload fails with 422 and custom message when configured.
    let res = app
        .post("/custom")
        .header("accept", "application/json")
        .attach(
            "calendar",
            Attachment::from_data(b"NOT A CALENDAR\r\n".to_vec(), "bad.ics"),
        )
        .await;
    res.assert_unprocessable();
    assert!(
        res.text()
            .contains("The calendar upload is not a valid calendar.")
    );

    // Missing UID fails CardDAV profile even though basic vCard parses.
    let vcf_no_uid = b"BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane Van Placeholder\r\nEND:VCARD\r\n";
    app.post("/contact")
        .header("accept", "application/json")
        .attach("contact", Attachment::from_data(vcf_no_uid.to_vec(), "nouid.vcf"))
        .await
        .assert_unprocessable();
}

#[tokio::test]
async fn rule_enforces_limits_and_blocks_xml_xxe() {
    let app = build_app();

    // Exceeds 64-byte tight limit.
    app.post("/tight")
        .header("accept", "application/json")
        .attach(
            "calendar",
            Attachment::from_data(VALID_ICS.as_bytes().to_vec(), "big.ics"),
        )
        .await
        .assert_unprocessable();

    // XML DOCTYPE / XXE declaration rejected.
    let xxe = r#"<?xml version="1.0"?><!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]><icalendar xmlns="urn:ietf:params:xml:ns:icalendar-2.0"><vcalendar/></icalendar>"#;
    app.post("/xml")
        .header("accept", "application/json")
        .json(serde_json::json!({ "payload": xxe }))
        .await
        .assert_unprocessable();

    // Valid xCal accepted.
    let valid_xcal = r#"<?xml version="1.0" encoding="UTF-8"?><icalendar xmlns="urn:ietf:params:xml:ns:icalendar-2.0"><vcalendar><properties><version><text>2.0</text></version><prodid><text>-//Example//Test//EN</text></prodid></properties><components><vevent><properties><uid><text>xcal-1@example.test</text></uid><dtstamp><date-time>2026-01-01T00:00:00Z</date-time></dtstamp><dtstart><date-time>2026-01-10T09:00:00Z</date-time></dtstart></properties></vevent></components></vcalendar></icalendar>"#;
    app.post("/xml")
        .header("accept", "application/json")
        .json(serde_json::json!({ "payload": valid_xcal }))
        .await
        .assert_ok()
        .assert_see("ok:xml");
}

#[test]
fn http_responses_and_mail_attachments_have_rfc_headers_and_filename_checks() {
    let cal = Reader::read(VALID_ICS, ReadOptions::NONE, Charset::Utf8).unwrap();
    let card = Reader::read(VALID_VCF, ReadOptions::NONE, Charset::Utf8).unwrap();

    let r_ical = ical_response(&cal).unwrap();
    assert_eq!(r_ical.headers()["content-type"], "text/calendar; charset=utf-8");
    assert_eq!(r_ical.headers()["content-disposition"], "inline");

    let r_dl = ical_download(&cal, "team-schedule.ics").unwrap();
    assert_eq!(
        r_dl.headers()["content-disposition"],
        "attachment; filename=\"team-schedule.ics\""
    );

    let r_utf8 = vcard_download(&card, "café.vcf").unwrap();
    assert_eq!(r_utf8.headers()["content-type"], "text/vcard; charset=utf-8");
    assert!(
        r_utf8.headers()["content-disposition"]
            .to_str()
            .unwrap()
            .contains("filename*=UTF-8''caf%C3%A9.vcf")
    );

    assert_eq!(
        jcal_response(&cal).unwrap().headers()["content-type"],
        "application/calendar+json; charset=utf-8"
    );
    assert_eq!(
        jcard_response(&card).unwrap().headers()["content-type"],
        "application/vcard+json; charset=utf-8"
    );
    assert_eq!(
        xcal_response(&cal).unwrap().headers()["content-type"],
        "application/calendar+xml; charset=utf-8"
    );
    assert_eq!(
        xcard_response(&card).unwrap().headers()["content-type"],
        "application/vcard+xml; charset=utf-8"
    );

    assert_eq!(
        cal.to_inline_response().unwrap().headers()["content-type"],
        "text/calendar; charset=utf-8"
    );
    assert_eq!(
        card.to_inline_response().unwrap().headers()["content-type"],
        "text/vcard; charset=utf-8"
    );
    assert_eq!(
        cal.to_json_response().unwrap().headers()["content-type"],
        "application/calendar+json; charset=utf-8"
    );
    assert_eq!(
        card.to_xml_response().unwrap().headers()["content-type"],
        "application/vcard+xml; charset=utf-8"
    );

    let att_cal = ical_attachment(&cal, "invite.ics").unwrap();
    assert_eq!(att_cal.file_name(), "invite.ics");
    let att_card = vcard_attachment(&card, "jane.vcf").unwrap();
    assert_eq!(att_card.file_name(), "jane.vcf");
    assert_eq!(
        vcard_response(&card).unwrap().headers()["content-type"],
        "text/vcard; charset=utf-8"
    );

    assert!(matches!(
        ical_response(&card),
        Err(AdapterError::WrongDocumentType { .. })
    ));
    assert!(matches!(
        vcard_response(&cal),
        Err(AdapterError::WrongDocumentType { .. })
    ));

    for bad in [
        "",
        "   ",
        "bad\r\nX-Injected: 1.ics",
        "../evil.ics",
        "a\\b.ics",
        "a\"b.ics",
        "a;b.ics",
    ] {
        assert!(
            matches!(ical_download(&cal, bad), Err(AdapterError::InvalidFilename(_))),
            "expected filename {bad:?} to be rejected"
        );
        assert!(
            matches!(ical_attachment(&cal, bad), Err(AdapterError::InvalidFilename(_))),
            "expected mail filename {bad:?} to be rejected"
        );
    }

    let _ = Document::new_vcalendar();
}
