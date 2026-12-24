//! Meetings from a calendar file (`.ics`, RFC 5545), read only: title,
//! people, times. Enough for what Outlook, Google and Apple export: repeated
//! meetings with their exceptions, and the time zones written in the file.
//! A zone that the file does not describe is taken as this PC's.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, NaiveTime, Weekday};

/// A larger file is not a calendar.
pub const MAX_FILE: u64 = 30 * 1024 * 1024;
/// Periods looked at for one repeated meeting (27 years of days).
const MAX_PERIODS: i64 = 10_000;

/// Times in seconds since 1970 (UTC).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub start: i64,
    pub end: i64,
    pub title: String,
    pub people: Vec<String>,
}

/// This PC's clock: a local time to UTC seconds.
pub fn pc_time(t: NaiveDateTime) -> i64 {
    let l = t.and_local_timezone(Local);
    // the hour that does not exist in spring: as if it were UTC, near enough
    l.earliest().map_or_else(|| t.and_utc().timestamp(), |t| t.timestamp())
}

/// The meetings of the file that are on between `from` and `to`, in order.
/// All-day ones (holidays, leave) are left out. None: not a calendar.
pub fn read(text: &str, from: i64, to: i64, local: &dyn Fn(NaiveDateTime) -> i64) -> Option<Vec<Event>> {
    let lines = unfold(text);
    if !lines.iter().any(|l| l.eq_ignore_ascii_case("BEGIN:VCALENDAR")) {
        return None;
    }
    let mut zones: HashMap<String, Vec<Change>> = HashMap::new();
    let mut events: Vec<Vec<Prop>> = Vec::new();
    // the components we are in; properties of an alarm are not the event's
    let mut inside: Vec<String> = Vec::new();
    let mut zone = (String::new(), Vec::new());
    let mut props: Vec<Prop> = Vec::new();
    let mut cancelled = false;
    for p in lines.iter().filter_map(|l| Prop::parse(l)) {
        match p.name.as_str() {
            "BEGIN" => {
                let c = p.value.to_uppercase();
                if ["VEVENT", "STANDARD", "DAYLIGHT"].contains(&c.as_str()) {
                    props.clear();
                }
                if c == "VTIMEZONE" {
                    zone = (String::new(), Vec::new());
                }
                inside.push(c);
            }
            "END" => match inside.pop().as_deref() {
                Some("VEVENT") => events.push(std::mem::take(&mut props)),
                Some("STANDARD" | "DAYLIGHT") => zone.1.extend(Change::new(&props)),
                Some("VTIMEZONE") => {
                    zones.insert(std::mem::take(&mut zone.0), std::mem::take(&mut zone.1));
                }
                _ => {}
            },
            "METHOD" => cancelled |= p.value.eq_ignore_ascii_case("CANCEL"),
            "TZID" if inside.last().is_some_and(|c| c == "VTIMEZONE") => zone.0 = p.value,
            _ if inside.last().is_some_and(|c| ["VEVENT", "STANDARD", "DAYLIGHT"].contains(&c.as_str())) => {
                props.push(p)
            }
            _ => {}
        }
    }
    if cancelled {
        return Some(Vec::new());
    }
    let clock = Clock { zones, local };
    // the occurrences moved or changed on their own
    let mut moved: HashSet<(String, i64)> = HashSet::new();
    for e in &events {
        if let (Some(uid), Some((t, _))) = (value(e, "UID"), prop(e, "RECURRENCE-ID").and_then(|p| clock.time(p))) {
            moved.insert((uid.to_string(), t));
        }
    }
    let mut out: Vec<Event> = events.iter().flat_map(|e| occurrences(e, from, to, &clock, &moved)).collect();
    out.sort_by(|a, b| (a.start, &a.title).cmp(&(b.start, &b.title)));
    out.dedup();
    Some(out)
}

/// The single meeting on at this moment, or about to begin (ten minutes).
/// None if there are two: the user must choose.
pub fn current(events: &[Event], now: i64) -> Option<&Event> {
    let mut on = events.iter().filter(|e| e.start - 600 <= now && now < e.end);
    let first = on.next()?;
    on.next().is_none().then_some(first)
}

fn occurrences(e: &[Prop], from: i64, to: i64, clock: &Clock, moved: &HashSet<(String, i64)>) -> Vec<Event> {
    let Some(at) = prop(e, "DTSTART") else { return Vec::new() };
    if value(e, "STATUS").is_some_and(|s| s.eq_ignore_ascii_case("CANCELLED")) {
        return Vec::new();
    }
    // a date alone: all day
    let Some((first, wall)) = clock.time(at) else { return Vec::new() };
    let length = match (prop(e, "DTEND").and_then(|p| clock.time(p)), value(e, "DURATION")) {
        (Some((end, _)), _) => end - first,
        (None, Some(d)) => duration(d).unwrap_or(0),
        _ => 0,
    };
    if length <= 0 {
        return Vec::new();
    }
    let uid = value(e, "UID").unwrap_or("");
    let alone = prop(e, "RECURRENCE-ID").is_some();
    let mut starts = vec![first];
    if let Some(r) = value(e, "RRULE").and_then(Rule::parse).filter(|_| !alone) {
        let until = r.until.as_ref().map(|u| match u {
            Until::Utc(t) => *t,
            Until::Wall(t) => clock.at(at, *t),
        });
        // two days more: the wall clock and UTC never differ by that much
        let last = chrono::DateTime::from_timestamp(to, 0).map_or(wall, |t| t.naive_utc() + Duration::days(2));
        starts = r.walls(wall, last).into_iter().map(|w| clock.at(at, w)).collect();
        starts.retain(|t| until.is_none_or(|u| *t <= u));
    }
    let left_out: HashSet<i64> = e
        .iter()
        .filter(|p| p.name == "EXDATE")
        .flat_map(|p| p.value.split(',').filter_map(|v| clock.time(&Prop { value: v.into(), ..p.clone() })))
        .map(|t| t.0)
        .collect();
    let title = unescape(value(e, "SUMMARY").unwrap_or(""));
    let people = people(e);
    starts
        .into_iter()
        .filter(|t| t + length > from && *t < to)
        .filter(|t| alone || !(left_out.contains(t) || moved.contains(&(uid.to_string(), *t))))
        .map(|start| Event { start, end: start + length, title: title.clone(), people: people.clone() })
        .collect()
}

// ------------------------------------------------------------------ people

/// The organizer and the people invited, by name; rooms are left out.
fn people(e: &[Prop]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for p in e.iter().filter(|p| p.name == "ORGANIZER").chain(e.iter().filter(|p| p.name == "ATTENDEE")) {
        let kind = p.param("CUTYPE").unwrap_or("").to_uppercase();
        if kind == "ROOM" || kind == "RESOURCE" {
            continue;
        }
        let name = match p.param("CN").map(str::trim).filter(|n| !n.is_empty() && !n.contains('@')) {
            Some(n) => n.trim_matches('\'').to_string(),
            None => from_address(p.value.rsplit(':').next().unwrap_or("")),
        };
        // « ; » separates the participants on the page
        let name = name.replace(';', ",").split_whitespace().collect::<Vec<_>>().join(" ");
        if !name.is_empty() && !out.iter().any(|o| o.to_lowercase() == name.to_lowercase()) {
            out.push(name);
        }
    }
    out
}

/// « marc.dubois@... » is Marc Dubois; other addresses say no name.
fn from_address(a: &str) -> String {
    let user = a.split('@').next().unwrap_or("");
    let parts: Vec<&str> = user.split('.').collect();
    if parts.len() < 2
        || parts.iter().any(|p| p.chars().count() < 2 || !p.chars().all(|c| c.is_alphabetic() || c == '-'))
    {
        return String::new();
    }
    let capital = |p: &&str| {
        let mut c = p.chars();
        c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
    };
    parts.iter().map(capital).collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------- lines

/// `NAME;PARAM=x;PARAM="a:b":value`
#[derive(Debug, Clone)]
struct Prop {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Prop {
    fn parse(line: &str) -> Option<Prop> {
        let mut quoted = false;
        let mut cuts = Vec::new();
        let mut colon = None;
        for (i, c) in line.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' if !quoted => cuts.push(i),
                ':' if !quoted => {
                    colon = Some(i);
                    break;
                }
                _ => {}
            }
        }
        let colon = colon?;
        cuts.push(colon);
        let name = line[..cuts[0]].trim().to_uppercase();
        let params = cuts
            .windows(2)
            .filter_map(|w| line[w[0] + 1..w[1]].split_once('='))
            .map(|(k, v)| (k.to_uppercase(), v.trim_matches('"').to_string()))
            .collect();
        Some(Prop { name, params, value: line[colon + 1..].trim().to_string() })
    }

    fn param(&self, name: &str) -> Option<&str> {
        self.params.iter().find(|p| p.0 == name).map(|p| p.1.as_str())
    }
}

fn prop<'a>(e: &'a [Prop], name: &str) -> Option<&'a Prop> {
    e.iter().find(|p| p.name == name)
}

fn value<'a>(e: &'a [Prop], name: &str) -> Option<&'a str> {
    prop(e, name).map(|p| p.value.as_str())
}

/// Long lines are cut, and go on after a space.
fn unfold(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in text.trim_start_matches('\u{feff}').lines() {
        match (l.strip_prefix([' ', '\t']), out.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => out.push(l.to_string()),
        }
    }
    out
}

fn unescape(v: &str) -> String {
    let mut out = String::new();
    let mut c = v.chars();
    while let Some(x) = c.next() {
        match x {
            '\\' => match c.next() {
                Some('n' | 'N') => out.push(' '),
                Some(y) => out.push(y),
                None => {}
            },
            _ => out.push(x),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ------------------------------------------------------------------- times

fn wall_time(v: &str) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(v.trim_end_matches(['Z', 'z']), "%Y%m%dT%H%M%S").ok()
}

/// `PT1H30M`, `P1D`, in seconds.
fn duration(v: &str) -> Option<i64> {
    let (mut total, mut n) = (0i64, String::new());
    for c in v.trim_start_matches('+').strip_prefix('P')?.chars() {
        if c.is_ascii_digit() {
            n.push(c);
            continue;
        }
        let unit = match c {
            'T' => continue,
            'W' => 604_800,
            'D' => 86_400,
            'H' => 3600,
            'M' => 60,
            'S' => 1,
            _ => return None,
        };
        total = total.checked_add(n.parse::<i64>().ok()?.checked_mul(unit)?)?;
        n.clear();
    }
    Some(total)
}

/// A change of offset in a time zone of the file (summer, winter).
#[derive(Debug, Clone)]
struct Change {
    start: NaiveDateTime,
    from: i64,
    to: i64,
    rule: Option<Rule>,
}

impl Change {
    fn new(props: &[Prop]) -> Option<Change> {
        let offset = |name: &str| -> Option<i64> {
            let v = value(props, name)?;
            let n: i64 = v.get(1..)?.parse().ok()?;
            let (h, m, s) = if v.len() > 5 { (n / 10_000, n / 100 % 100, n % 100) } else { (n / 100, n % 100, 0) };
            let secs = h * 3600 + m * 60 + s;
            Some(if v.starts_with('-') { -secs } else { secs })
        };
        Some(Change {
            start: wall_time(value(props, "DTSTART")?)?,
            from: offset("TZOFFSETFROM")?,
            to: offset("TZOFFSETTO")?,
            rule: value(props, "RRULE").and_then(Rule::parse),
        })
    }

    /// The last time this change came at or before `t`.
    fn last(&self, t: NaiveDateTime) -> Option<NaiveDateTime> {
        let Some(r) = &self.rule else { return Some(self.start).filter(|s| *s <= t) };
        let until = match r.until {
            Some(Until::Wall(u)) => Some(u),
            Some(Until::Utc(u)) => chrono::DateTime::from_timestamp(u + self.from, 0).map(|u| u.naive_utc()),
            None => None,
        };
        // it comes every year: this one and the one before are enough
        let from = NaiveDate::from_ymd_opt(t.year() - 1, self.start.month(), 1)?.and_time(self.start.time());
        let start = self.start.max(from);
        let mut all = r.walls(start, t);
        if start == self.start {
            all.push(start);
        }
        all.into_iter().filter(|s| *s <= t && until.is_none_or(|u| *s <= u)).max()
    }
}

struct Clock<'a> {
    zones: HashMap<String, Vec<Change>>,
    local: &'a dyn Fn(NaiveDateTime) -> i64,
}

impl Clock<'_> {
    /// The wall time `t` in the zone of property `p`, in UTC seconds.
    fn at(&self, p: &Prop, t: NaiveDateTime) -> i64 {
        if p.value.ends_with(['Z', 'z']) {
            return t.and_utc().timestamp();
        }
        let Some(z) = p.param("TZID").and_then(|z| self.zones.get(z)).filter(|z| !z.is_empty()) else {
            return (self.local)(t);
        };
        let now = z.iter().filter_map(|c| Some((c.last(t)?, c.to))).max_by_key(|c| c.0);
        // before any change: what the first one starts from
        let offset = now.map_or_else(|| z.iter().min_by_key(|c| c.start).map_or(0, |c| c.from), |c| c.1);
        t.and_utc().timestamp() - offset
    }

    /// UTC seconds and the wall time; None for a date alone.
    fn time(&self, p: &Prop) -> Option<(i64, NaiveDateTime)> {
        let wall = wall_time(&p.value)?;
        Some((self.at(p, wall), wall))
    }
}

// ------------------------------------------------------------- repetitions

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Freq {
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Debug, Clone)]
enum Until {
    Utc(i64),
    Wall(NaiveDateTime),
}

#[derive(Debug, Clone)]
struct Rule {
    freq: Freq,
    interval: i64,
    count: Option<usize>,
    until: Option<Until>,
    /// The day, and which one of the month (2: second, -1: last, 0: all).
    days: Vec<(i32, Weekday)>,
    month_days: Vec<i32>,
    months: Vec<u32>,
    positions: Vec<i32>,
    week_start: Weekday,
}

fn weekday(v: &str) -> Option<Weekday> {
    Some(match v {
        "MO" => Weekday::Mon,
        "TU" => Weekday::Tue,
        "WE" => Weekday::Wed,
        "TH" => Weekday::Thu,
        "FR" => Weekday::Fri,
        "SA" => Weekday::Sat,
        "SU" => Weekday::Sun,
        _ => return None,
    })
}

impl Rule {
    /// None: a rule we do not follow (hours, weeks of the year...); the
    /// first meeting is still shown.
    fn parse(v: &str) -> Option<Rule> {
        let mut r = Rule {
            freq: Freq::Daily,
            interval: 1,
            count: None,
            until: None,
            days: Vec::new(),
            month_days: Vec::new(),
            months: Vec::new(),
            positions: Vec::new(),
            week_start: Weekday::Mon,
        };
        let mut freq = None;
        for (k, v) in v.split(';').filter_map(|p| p.split_once('=')) {
            let v = v.trim().to_uppercase();
            let numbers = || v.split(',').map(|n| n.trim().parse::<i32>().ok()).collect::<Option<Vec<_>>>();
            match k.trim().to_uppercase().as_str() {
                "FREQ" => {
                    freq = Some(match v.as_str() {
                        "DAILY" => Freq::Daily,
                        "WEEKLY" => Freq::Weekly,
                        "MONTHLY" => Freq::Monthly,
                        "YEARLY" => Freq::Yearly,
                        _ => return None,
                    })
                }
                "INTERVAL" => r.interval = v.parse().ok().filter(|i| (1..=1000).contains(i))?,
                "COUNT" => r.count = Some(v.parse().ok()?),
                "UNTIL" => {
                    let day = || NaiveDate::parse_from_str(&v, "%Y%m%d").ok()?.and_hms_opt(23, 59, 59);
                    r.until = Some(match wall_time(&v) {
                        Some(t) if v.ends_with('Z') => Until::Utc(t.and_utc().timestamp()),
                        Some(t) => Until::Wall(t),
                        None => Until::Wall(day()?),
                    })
                }
                "BYDAY" => {
                    for d in v.split(',') {
                        let cut = d.len().checked_sub(2).filter(|c| d.is_char_boundary(*c))?;
                        let (n, d) = d.split_at(cut);
                        r.days.push((if n.is_empty() { 0 } else { n.parse().ok()? }, weekday(d)?));
                    }
                }
                "BYMONTHDAY" => r.month_days = numbers()?,
                "BYMONTH" => r.months = numbers()?.into_iter().map(|m| m as u32).collect(),
                "BYSETPOS" => r.positions = numbers()?,
                "WKST" => r.week_start = weekday(&v)?,
                _ => return None,
            }
        }
        r.freq = freq?;
        Some(r)
    }

    /// The wall times of the repetitions, from `start` up to `last`.
    fn walls(&self, start: NaiveDateTime, last: NaiveDateTime) -> Vec<NaiveDateTime> {
        let (day, time): (NaiveDate, NaiveTime) = (start.date(), start.time());
        let mut out = Vec::new();
        let mut n = 0;
        for i in 0..MAX_PERIODS {
            let Some((begin, mut days)) = self.period(day, i * self.interval) else { break };
            if begin > last.date() {
                break;
            }
            days.sort();
            if !self.positions.is_empty() {
                let len = days.len() as i32;
                let picked = self.positions.iter().map(|p| if *p > 0 { p - 1 } else { len + p });
                let picked: HashSet<i32> = picked.collect();
                days =
                    days.into_iter().enumerate().filter(|(i, _)| picked.contains(&(*i as i32))).map(|d| d.1).collect();
            }
            for d in days.into_iter().filter(|d| *d >= day) {
                n += 1;
                if self.count.is_some_and(|c| n > c) || d.and_time(time) > last {
                    return out;
                }
                out.push(d.and_time(time));
            }
        }
        out
    }

    /// The days of the period `n` days, weeks, months or years after `day`,
    /// and the first day of that period.
    fn period(&self, day: NaiveDate, n: i64) -> Option<(NaiveDate, Vec<NaiveDate>)> {
        let month_ok = |d: &NaiveDate| self.months.is_empty() || self.months.contains(&d.month());
        let day_ok = |d: &NaiveDate| self.days.is_empty() || self.days.iter().any(|x| x.1 == d.weekday());
        match self.freq {
            Freq::Daily => {
                let d = day.checked_add_signed(Duration::days(n))?;
                Some((d, vec![d].into_iter().filter(|d| month_ok(d) && day_ok(d)).collect()))
            }
            Freq::Weekly => {
                let back = (7 + day.weekday().num_days_from_monday() - self.week_start.num_days_from_monday()) % 7;
                let begin = day.checked_add_signed(Duration::days(n * 7 - back as i64))?;
                let days = (0..7).filter_map(|i| begin.checked_add_signed(Duration::days(i)));
                let wanted =
                    |d: &NaiveDate| if self.days.is_empty() { d.weekday() == day.weekday() } else { day_ok(d) };
                Some((begin, days.filter(|d| wanted(d) && month_ok(d)).collect()))
            }
            Freq::Monthly => {
                let m = day.year() as i64 * 12 + day.month0() as i64 + n;
                let begin = NaiveDate::from_ymd_opt((m / 12) as i32, (m % 12) as u32 + 1, 1)?;
                Some((begin, if month_ok(&begin) { self.in_month(begin, day) } else { Vec::new() }))
            }
            Freq::Yearly => {
                let year = day.year() + n as i32;
                let begin = NaiveDate::from_ymd_opt(year, 1, 1)?;
                let months = if self.months.is_empty() { vec![day.month()] } else { self.months.clone() };
                let firsts = months.into_iter().filter_map(|m| NaiveDate::from_ymd_opt(year, m, 1));
                Some((begin, firsts.flat_map(|f| self.in_month(f, day)).collect()))
            }
        }
    }

    fn in_month(&self, first: NaiveDate, day: NaiveDate) -> Vec<NaiveDate> {
        let all: Vec<NaiveDate> = first.iter_days().take_while(|d| d.month() == first.month()).collect();
        let len = all.len() as i32;
        let ok = |d: &&NaiveDate| {
            let n = d.day() as i32;
            if self.days.is_empty() && self.month_days.is_empty() {
                return d.day() == day.day();
            }
            let by_number = self.month_days.is_empty() || self.month_days.iter().any(|m| *m == n || len + 1 + m == n);
            // the first Tuesday, the last Friday
            let (nth, nth_last) = ((n - 1) / 7 + 1, -((len - n) / 7 + 1));
            let by_name = self.days.is_empty()
                || self.days.iter().any(|(k, w)| *w == d.weekday() && (*k == 0 || *k == nth || *k == nth_last));
            by_number && by_name
        };
        all.iter().filter(ok).copied().collect()
    }
}
