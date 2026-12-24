//! Calendar files as Outlook, Google and Apple write them.

use chrono::NaiveDateTime;
use meetingai_core::calendar::{current, read, Event};

/// The PC is in Paris in winter.
fn paris(t: NaiveDateTime) -> i64 {
    t.and_utc().timestamp() - 3600
}

fn utc(s: &str) -> i64 {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M").unwrap().and_utc().timestamp()
}

fn cal(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{}\r\nEND:VCALENDAR\r\n", body.trim().replace('\n', "\r\n"))
}

fn between(body: &str, from: &str, to: &str) -> Vec<Event> {
    read(&cal(body), utc(from), utc(to), &paris).unwrap()
}

fn starts(ev: &[Event]) -> Vec<String> {
    ev.iter().map(|e| chrono::DateTime::from_timestamp(e.start, 0).unwrap().format("%m-%d %H:%M").to_string()).collect()
}

const OUTLOOK_ZONE: &str = "BEGIN:VTIMEZONE
TZID:Romance Standard Time
BEGIN:STANDARD
DTSTART:16010101T030000
TZOFFSETFROM:+0200
TZOFFSETTO:+0100
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=10
END:STANDARD
BEGIN:DAYLIGHT
DTSTART:16010101T020000
TZOFFSETFROM:+0100
TZOFFSETTO:+0200
RRULE:FREQ=YEARLY;INTERVAL=1;BYDAY=-1SU;BYMONTH=3
END:DAYLIGHT
END:VTIMEZONE
";

#[test]
fn an_outlook_invitation() {
    let body = format!(
        "METHOD:REQUEST
{OUTLOOK_ZONE}BEGIN:VEVENT
UID:1
ORGANIZER;CN=\"Dubois, Marc\":mailto:marc.dubois@exemple.fr
ATTENDEE;ROLE=REQ-PARTICIPANT;CN=Zoé Martin;RSVP=TRUE:mailto:zoe@exemple.fr
ATTENDEE;CN=nicolas.petit@exemple.fr:mailto:nicolas.petit@exemple.fr
ATTENDEE;CN=info@exemple.fr:mailto:info@exemple.fr
ATTENDEE;CUTYPE=ROOM;CN=Salle A:mailto:salle@exemple.fr
ATTENDEE;CN=ZOÉ MARTIN:mailto:zoe2@exemple.fr
BEGIN:VALARM
TRIGGER:-PT15M
SUMMARY:Rappel
DTSTART:20200101T000000Z
END:VALARM
SUMMARY;LANGUAGE=fr:Point budget\\, équipe
 \\; suite
DTSTART;TZID=Romance Standard Time:20270112T140000
DTEND;TZID=Romance Standard Time:20270112T150000
END:VEVENT"
    );
    let ev = between(&body, "2027-01-12 00:00", "2027-01-13 00:00");
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0].title, "Point budget, équipe; suite");
    assert_eq!((ev[0].start, ev[0].end), (utc("2027-01-12 13:00"), utc("2027-01-12 14:00")));
    assert_eq!(ev[0].people, ["Dubois, Marc", "Zoé Martin", "Nicolas Petit"]);
}

#[test]
fn a_weekly_meeting_keeps_its_hour_in_summer_and_its_exceptions() {
    let body = format!(
        "{OUTLOOK_ZONE}BEGIN:VEVENT
UID:w
SUMMARY:Hebdo
DTSTART;TZID=Romance Standard Time:20260106T100000
DTEND;TZID=Romance Standard Time:20260106T103000
RRULE:FREQ=WEEKLY;BYDAY=TU
EXDATE;TZID=Romance Standard Time:20260324T100000
END:VEVENT
BEGIN:VEVENT
UID:w
SUMMARY:Hebdo déplacé
RECURRENCE-ID;TZID=Romance Standard Time:20260407T100000
DTSTART;TZID=Romance Standard Time:20260408T160000
DTEND;TZID=Romance Standard Time:20260408T163000
END:VEVENT"
    );
    let ev = between(&body, "2026-03-15 00:00", "2026-04-16 00:00");
    // 10:00 in Paris is 9:00 UTC in winter, 8:00 in summer (from 29 March)
    assert_eq!(starts(&ev), ["03-17 09:00", "03-31 08:00", "04-08 14:00", "04-14 08:00"]);
    assert_eq!(ev[2].title, "Hebdo déplacé");
}

#[test]
fn repetitions() {
    let rule = |start: &str, r: &str| {
        let b = format!("BEGIN:VEVENT\nUID:r\nDTSTART:{start}Z\nDURATION:PT1H\nRRULE:{r}\nEND:VEVENT");
        starts(&between(&b, "2026-01-01 00:00", "2026-07-01 00:00"))
    };
    let days = |v: Vec<String>| v.iter().map(|s| s[..5].to_string()).collect::<Vec<_>>();
    // Outlook writes the second Tuesday this way, Google the other
    let second = ["01-13", "02-10", "03-10", "04-14", "05-12", "06-09"];
    assert_eq!(days(rule("20260113T090000", "FREQ=MONTHLY;BYDAY=TU;BYSETPOS=2")), second);
    assert_eq!(days(rule("20260113T090000", "FREQ=MONTHLY;BYDAY=2TU")), second);
    assert_eq!(days(rule("20260130T090000", "FREQ=MONTHLY;BYDAY=-1FR;COUNT=3")), ["01-30", "02-27", "03-27"]);
    assert_eq!(days(rule("20260131T090000", "FREQ=MONTHLY;COUNT=3")), ["01-31", "03-31", "05-31"], "no 31 February");
    assert_eq!(days(rule("20260131T090000", "FREQ=MONTHLY;BYMONTHDAY=-1;COUNT=3")), ["01-31", "02-28", "03-31"]);
    // the first week counts from its Monday, days before the start do not count
    assert_eq!(
        days(rule("20260107T090000", "FREQ=WEEKLY;INTERVAL=2;BYDAY=MO,WE;COUNT=4")),
        ["01-07", "01-19", "01-21", "02-02"]
    );
    assert_eq!(
        days(rule("20260105T090000", "FREQ=DAILY;BYDAY=MO,TU,WE,TH,FR;UNTIL=20260112T090000Z")),
        ["01-05", "01-06", "01-07", "01-08", "01-09", "01-12"],
        "the last one is included"
    );
    assert_eq!(days(rule("20260105T090000", "FREQ=DAILY;INTERVAL=2;UNTIL=20260109")), ["01-05", "01-07", "01-09"]);
    assert_eq!(days(rule("20200229T090000", "FREQ=YEARLY;BYMONTH=6;BYMONTHDAY=24")), ["06-24"]);
    // begun long ago, and not a rule we follow: the first one only
    assert_eq!(rule("20100101T090000", "FREQ=DAILY").len(), 181);
    assert_eq!(rule("20260105T090000", "FREQ=HOURLY"), ["01-05 09:00"]);
}

#[test]
fn what_is_left_out() {
    let ev = |more: &str| format!("BEGIN:VEVENT\nUID:x\nSUMMARY:X\n{more}\nEND:VEVENT");
    let day = |b: &str| between(b, "2027-01-12 00:00", "2027-01-13 00:00").len();
    let timed = "DTSTART:20270112T090000Z\nDTEND:20270112T100000Z";
    assert_eq!(day(&ev(timed)), 1);
    assert_eq!(day(&ev(&format!("{timed}\nSTATUS:CANCELLED"))), 0);
    assert_eq!(day(&format!("METHOD:CANCEL\n{}", ev(timed))), 0);
    assert_eq!(day(&ev("DTSTART;VALUE=DATE:20270112\nDTEND;VALUE=DATE:20270113")), 0, "all day");
    assert_eq!(day(&ev("DTSTART:20270112T090000Z")), 0, "a reminder without a length");
    assert_eq!(day(&ev("DTSTART:20270111T233000Z\nDTEND:20270112T000000Z")), 0, "over when the day begins");
    assert_eq!(day(&ev("DTSTART:n'importe quoi\nDTEND:\nRRULE:FREQ=;BYDAY=é")), 0);
    assert!(read("bonjour", 0, 1, &paris).is_none(), "not a calendar");
}

#[test]
fn a_zone_the_file_does_not_describe_is_the_pcs() {
    let b = "BEGIN:VEVENT\nUID:g\nSUMMARY:G\nDTSTART;TZID=Europe/Paris:20270112T140000\nDURATION:PT45M\nEND:VEVENT";
    let ev = between(b, "2027-01-12 00:00", "2027-01-13 00:00");
    assert_eq!((ev[0].start, ev[0].end), (utc("2027-01-12 13:00"), utc("2027-01-12 13:45")));
}

#[test]
fn the_meeting_now() {
    let e = |start: &str, end: &str| Event { start: utc(start), end: utc(end), title: start.into(), people: vec![] };
    let one = [e("2027-01-12 09:00", "2027-01-12 10:00"), e("2027-01-12 10:30", "2027-01-12 11:00")];
    let at = |ev: &[Event], t: &str| current(ev, utc(t)).map(|e| e.title.clone());
    assert_eq!(at(&one, "2027-01-12 08:49"), None);
    assert_eq!(at(&one, "2027-01-12 08:55").as_deref(), Some("2027-01-12 09:00"), "about to begin");
    assert_eq!(at(&one, "2027-01-12 09:59").as_deref(), Some("2027-01-12 09:00"));
    assert_eq!(at(&one, "2027-01-12 10:00"), None, "over");
    let two = [one[0].clone(), e("2027-01-12 09:30", "2027-01-12 10:30")];
    assert_eq!(at(&two, "2027-01-12 09:40"), None, "two at once: the user chooses");
}
