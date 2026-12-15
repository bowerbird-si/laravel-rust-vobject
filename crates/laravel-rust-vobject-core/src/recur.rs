//! Recurrence iterators (`RRuleIterator`, `RDateIterator`, `EventIterator`), `VCalendar::expand`,
//! and component `is_in_time_range` matching `Sabre\VObject\Recur\*`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::{BTreeMap, HashSet};

use jiff::civil::{Date, DateTime as CivilDateTime, Time, Weekday};
use jiff::tz::TimeZone;
use jiff::{SignedDuration, ZonedDateTime};

use crate::datetime::{DateTimeParser, ParsedDateOrDuration};
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Child, Component, Document, Property, ValueType, parse_recur_string};
use crate::util::{count_component_properties, estimate_component_bytes};

/// Upper timestamp limit matching `RRuleIterator::dateUpperLimit` (`9999-12-31T23:59:59Z`).
pub const DATE_UPPER_LIMIT: i64 = 253_402_300_799;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Frequency {
    Secondly,
    Minutely,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

/// Iterator over RFC 5545 `RRULE` occurrences matching `Sabre\VObject\Recur\RRuleIterator`.
#[derive(Debug, Clone)]
pub struct RRuleIterator {
    start_date: ZonedDateTime,
    current_date: Option<ZonedDateTime>,
    hour_jump: i64,
    frequency: Frequency,
    count: Option<usize>,
    interval: i64,
    until: Option<ZonedDateTime>,
    by_hour: Option<Vec<i8>>,
    by_day: Option<Vec<String>>,
    by_month_day: Option<Vec<i8>>,
    by_year_day: Option<Vec<i16>>,
    by_week_no: Option<Vec<i8>>,
    by_month: Option<Vec<i8>>,
    by_set_pos: Option<Vec<i16>>,
    week_start: u8, // 0=SU..6=SA matching PHP `format('w')`
    counter: usize,
    steps_used: usize,
    limits: Limits,
}

impl RRuleIterator {
    /// Creates an `RRuleIterator` from an RRULE string and start date/time.
    ///
    /// Mirrors PHP's `new RRuleIterator($rrule, $startDate)`.
    pub fn from_str(rrule: &str, start_date: ZonedDateTime, limits: Limits) -> Result<Self, VObjectError> {
        let parts = parse_recur_string(rrule)?;
        Self::from_parts(&parts, start_date, limits)
    }

    /// Creates an `RRuleIterator` from pre-parsed `(KEY, Vec<VAL>)` RRULE parts.
    pub fn from_parts(
        parts: &[(String, Vec<String>)],
        start_date: ZonedDateTime,
        limits: Limits,
    ) -> Result<Self, VObjectError> {
        const MAX_RRULE_PARTS: usize = 64;
        if parts.len() > MAX_RRULE_PARTS {
            return Err(VObjectError::LimitExceeded {
                limit: "max_parameters_per_property",
                detail: format!("RRULE exceeded {MAX_RRULE_PARTS} distinct parts"),
            });
        }
        let mut frequency: Option<Frequency> = None;
        let mut count: Option<usize> = None;
        let mut interval: i64 = 1;
        let mut until: Option<ZonedDateTime> = None;
        let mut by_hour: Option<Vec<i8>> = None;
        let mut by_day: Option<Vec<String>> = None;
        let mut by_month_day: Option<Vec<i8>> = None;
        let mut by_year_day: Option<Vec<i16>> = None;
        let mut by_week_no: Option<Vec<i8>> = None;
        let mut by_month: Option<Vec<i8>> = None;
        let mut by_set_pos: Option<Vec<i16>> = None;
        let mut week_start: u8 = 1; // MO

        for (raw_key, vals) in parts {
            let key = raw_key.to_ascii_uppercase();
            let first = vals.first().map_or("", String::as_str);
            match key.as_str() {
                "FREQ" => {
                    frequency = Some(match first.to_ascii_lowercase().as_str() {
                        "secondly" => Frequency::Secondly,
                        "minutely" => Frequency::Minutely,
                        "hourly" => Frequency::Hourly,
                        "daily" => Frequency::Daily,
                        "weekly" => Frequency::Weekly,
                        "monthly" => Frequency::Monthly,
                        "yearly" => Frequency::Yearly,
                        other => {
                            return Err(VObjectError::InvalidData(format!(
                                "Unknown value for FREQ={}",
                                other.to_ascii_uppercase()
                            )));
                        }
                    });
                }
                "UNTIL" => {
                    let parsed = match DateTimeParser::parse(first, Some(start_date.time_zone()))? {
                        ParsedDateOrDuration::DateTime(z) => z,
                        ParsedDateOrDuration::Duration(_) => {
                            return Err(VObjectError::InvalidData(format!(
                                "Invalid UNTIL in RRULE: {first}"
                            )));
                        }
                    };
                    // Match sabre/vobject: clamp UNTIL < startDate to startDate.
                    until = Some(if parsed.timestamp() < start_date.timestamp() {
                        start_date.clone()
                    } else {
                        parsed
                    });
                }
                "INTERVAL" => {
                    let val = first.parse::<i64>().unwrap_or(0);
                    if !(1..=100_000).contains(&val) {
                        return Err(VObjectError::InvalidData(
                            "INTERVAL in RRULE must be a positive integer between 1 and 100000!".to_owned(),
                        ));
                    }
                    interval = val;
                }
                "COUNT" => {
                    let val = first.parse::<i64>().unwrap_or(0);
                    if val < 1 {
                        return Err(VObjectError::InvalidData(
                            "COUNT in RRULE must be a positive integer!".to_owned(),
                        ));
                    }
                    count = Some(val as usize);
                }
                "BYSECOND" | "BYMINUTE" => {
                    // Parsed and stored in sabre/vobject (not expanded by next* in 5.0.0).
                }
                "BYHOUR" => {
                    let mut hs = Vec::with_capacity(vals.len().min(24));
                    for v in vals {
                        let h = v
                            .parse::<i8>()
                            .map_err(|_| VObjectError::InvalidData(format!("Invalid BYHOUR value: {v}")))?;
                        if !hs.contains(&h) {
                            hs.push(h);
                        }
                    }
                    by_hour = Some(hs);
                }
                "BYDAY" => {
                    let mut ds = Vec::with_capacity(vals.len().min(77));
                    for v in vals {
                        let up = v.to_ascii_uppercase();
                        if !is_valid_byday_part(&up) {
                            return Err(VObjectError::InvalidData(format!(
                                "Invalid part in BYDAY clause: {v}"
                            )));
                        }
                        if !ds.contains(&up) {
                            ds.push(up);
                        }
                    }
                    by_day = Some(ds);
                }
                "BYMONTHDAY" => {
                    let mut mds = Vec::with_capacity(vals.len().min(62));
                    for v in vals {
                        let md = v.parse::<i8>().map_err(|_| {
                            VObjectError::InvalidData(format!("Invalid BYMONTHDAY value: {v}"))
                        })?;
                        if !mds.contains(&md) {
                            mds.push(md);
                        }
                    }
                    by_month_day = Some(mds);
                }
                "BYYEARDAY" => {
                    let mut yds = Vec::with_capacity(vals.len().min(732));
                    for v in vals {
                        let yd = v.parse::<i16>().map_err(|_| {
                            VObjectError::InvalidData(
                                "BYYEARDAY in RRULE must have value(s) from 1 to 366, or -366 to -1!"
                                    .to_owned(),
                            )
                        })?;
                        if !(-366..=-1).contains(&yd) && !(1..=366).contains(&yd) {
                            return Err(VObjectError::InvalidData(
                                "BYYEARDAY in RRULE must have value(s) from 1 to 366, or -366 to -1!"
                                    .to_owned(),
                            ));
                        }
                        if !yds.contains(&yd) {
                            yds.push(yd);
                        }
                    }
                    by_year_day = Some(yds);
                }
                "BYWEEKNO" => {
                    let mut wns = Vec::with_capacity(vals.len().min(106));
                    for v in vals {
                        let wn = v.parse::<i8>().map_err(|_| {
                            VObjectError::InvalidData(
                                "BYWEEKNO in RRULE must have value(s) from 1 to 53, or -53 to -1!".to_owned(),
                            )
                        })?;
                        if !(-53..=-1).contains(&wn) && !(1..=53).contains(&wn) {
                            return Err(VObjectError::InvalidData(
                                "BYWEEKNO in RRULE must have value(s) from 1 to 53, or -53 to -1!".to_owned(),
                            ));
                        }
                        if !wns.contains(&wn) {
                            wns.push(wn);
                        }
                    }
                    by_week_no = Some(wns);
                }
                "BYMONTH" => {
                    let mut ms = Vec::with_capacity(vals.len().min(12));
                    for v in vals {
                        let m = v.parse::<i8>().map_err(|_| {
                            VObjectError::InvalidData(
                                "BYMONTH in RRULE must have value(s) between 1 and 12!".to_owned(),
                            )
                        })?;
                        if !(1..=12).contains(&m) {
                            return Err(VObjectError::InvalidData(
                                "BYMONTH in RRULE must have value(s) between 1 and 12!".to_owned(),
                            ));
                        }
                        if !ms.contains(&m) {
                            ms.push(m);
                        }
                    }
                    by_month = Some(ms);
                }
                "BYSETPOS" => {
                    let mut seen = HashSet::with_capacity(vals.len().min(732));
                    let mut sps = Vec::with_capacity(vals.len().min(732));
                    for v in vals {
                        let sp = v
                            .parse::<i16>()
                            .map_err(|_| VObjectError::InvalidData(format!("Invalid BYSETPOS value: {v}")))?;
                        if !(-366..=-1).contains(&sp) && !(1..=366).contains(&sp) {
                            return Err(VObjectError::InvalidData(
                                "BYSETPOS in RRULE must have value(s) from 1 to 366, or -366 to -1!"
                                    .to_owned(),
                            ));
                        }
                        if seen.insert(sp) {
                            sps.push(sp);
                        }
                    }
                    by_set_pos = Some(sps);
                }
                "WKST" => {
                    week_start = day_code_to_w(&first.to_ascii_uppercase())
                        .ok_or_else(|| VObjectError::InvalidData(format!("Invalid WKST value: {first}")))?;
                }
                other => {
                    return Err(VObjectError::InvalidData(format!("Not supported: {other}")));
                }
            }
        }

        let freq =
            frequency.ok_or_else(|| VObjectError::InvalidData("FREQ is required in RRULE".to_owned()))?;

        Ok(Self {
            current_date: Some(start_date.clone()),
            start_date,
            hour_jump: 0,
            frequency: freq,
            count,
            interval,
            until,
            by_hour,
            by_day,
            by_month_day,
            by_year_day,
            by_week_no,
            by_month,
            by_set_pos,
            week_start,
            counter: 0,
            steps_used: 0,
            limits,
        })
    }

    fn charge_step(&mut self, context: &str) -> Result<(), VObjectError> {
        self.steps_used = self.steps_used.saturating_add(1);
        if self.steps_used > self.limits.max_rrule_steps {
            return Err(VObjectError::LimitExceeded {
                limit: "max_rrule_steps",
                detail: format!("{context} exceeded {} steps", self.limits.max_rrule_steps),
            });
        }
        Ok(())
    }

    /// Returns the current occurrence, or `None` if exhausted.
    #[must_use]
    pub fn current(&self) -> Option<ZonedDateTime> {
        if !self.valid() {
            return None;
        }
        self.current_date.clone()
    }

    /// Returns the 0-based index of the current occurrence.
    #[must_use]
    pub const fn key(&self) -> usize {
        self.counter
    }

    /// Returns `true` if the iterator points at a valid occurrence within configured [`Limits`].
    #[must_use]
    pub fn valid(&self) -> bool {
        if self.counter >= self.limits.max_recurrences {
            return false;
        }
        let Some(ref cur) = self.current_date else {
            return false;
        };
        let year = cur.year();
        if year < self.limits.min_year || year > self.limits.max_year {
            return false;
        }
        if let Some(c) = self.count {
            return self.counter < c;
        }
        match &self.until {
            Some(u) => cur.timestamp() <= u.timestamp(),
            None => true,
        }
    }

    /// Resets the iterator back to `start_date`.
    pub fn rewind(&mut self) {
        self.current_date = Some(self.start_date.clone());
        self.counter = 0;
        self.steps_used = 0;
        self.hour_jump = 0;
    }

    /// Returns `true` if neither `COUNT` nor `UNTIL` is set.
    #[must_use]
    pub const fn is_infinite(&self) -> bool {
        self.count.is_none() && self.until.is_none()
    }

    /// Advances the iterator until `current() >= dt` (or exhausted), bounded by `max_rrule_steps`.
    pub fn fast_forward(&mut self, dt: &ZonedDateTime) -> Result<(), VObjectError> {
        while self.valid()
            && self
                .current_date
                .as_ref()
                .is_some_and(|c| c.timestamp() < dt.timestamp())
        {
            self.charge_step("RRULE fast_forward")?;
            self.advance()?;
        }
        Ok(())
    }

    /// Advances to the next occurrence, enforcing cumulative `max_rrule_steps` and monotonic
    /// forward progress.
    pub fn advance(&mut self) -> Result<(), VObjectError> {
        let Some(prev) = self.current_date.clone() else {
            self.counter += 1;
            return Ok(());
        };
        self.charge_step("RRULE advance")?;
        let had_hour_jump = self.hour_jump != 0;
        match self.frequency {
            Frequency::Hourly => self.next_hourly(),
            Frequency::Daily => self.next_daily()?,
            Frequency::Weekly => self.next_weekly()?,
            Frequency::Monthly => self.next_monthly()?,
            Frequency::Yearly => self.next_yearly()?,
            Frequency::Secondly => self.next_subhourly(1),
            Frequency::Minutely => self.next_subhourly(60),
        }
        // Guarantee strict forward progress so no malformed rule or overflow can stall.
        if let Some(ref next) = self.current_date {
            let made_progress =
                next.timestamp() > prev.timestamp() || (had_hour_jump && next.datetime() > prev.datetime());
            if !made_progress || next.year() > self.limits.max_year {
                self.current_date = None;
            }
        }
        self.counter += 1;
        Ok(())
    }

    fn next_subhourly(&mut self, unit_secs: i64) {
        let Some(prev) = self.current_date.clone() else {
            return;
        };
        let Some(delta) = self.interval.checked_mul(unit_secs) else {
            self.current_date = None;
            return;
        };
        match prev.checked_add(SignedDuration::from_secs(delta)) {
            Ok(next) if next.year() <= self.limits.max_year => self.current_date = Some(next),
            _ => self.current_date = None,
        }
    }

    fn start_time(&self) -> Time {
        self.start_date.time()
    }

    fn set_civil_date_with_start_time(&self, date: Date, tz: &TimeZone) -> Option<ZonedDateTime> {
        let civil = CivilDateTime::from_parts(date, self.start_time());
        // Match PHP DateTime::modify($startTime) on spring-forward gap: advance forward over gap.
        civil.to_zoned_datetime(tz.clone()).ok()
    }

    fn next_hourly(&mut self) {
        let Some(prev) = self.current_date.clone() else {
            return;
        };
        let tz = prev.time_zone().clone();
        // Match PHP DateTimeImmutable::modify("+N hours"): adds N hours to civil clock time,
        // jumping forward over non-existent DST gap hours, and adjusts back on next tick.
        let total_mins =
            (prev.hour() as i64) * 60 + (prev.minute() as i64) + self.interval.saturating_mul(60);
        let add_days = total_mins.div_euclid(1440);
        let rem_mins = total_mins.rem_euclid(1440);
        let new_h = (rem_mins / 60) as i8;
        let new_m = (rem_mins % 60) as i8;
        let Some(new_date) = add_days_safe(prev.date(), add_days) else {
            self.current_date = None;
            return;
        };
        let Ok(time) = Time::new(new_h, new_m, prev.second(), 0) else {
            self.current_date = None;
            return;
        };
        let civil = CivilDateTime::from_parts(new_date, time);
        let Ok(mut cur) = civil.to_zoned_datetime(tz) else {
            self.current_date = None;
            return;
        };

        if self.hour_jump == 0 {
            if self.interval > 1 {
                let expected_hour = ((prev.hour() as i64) + self.interval).rem_euclid(24);
                let actual_hour = cur.hour() as i64;
                self.hour_jump = actual_hour - expected_hour;
            }
        } else {
            if let Ok(adj) = cur.checked_sub(SignedDuration::from_hours(self.hour_jump)) {
                cur = adj;
            }
            self.hour_jump = 0;
        }
        self.current_date = Some(cur);
    }

    fn next_daily(&mut self) -> Result<(), VObjectError> {
        let Some(mut cur) = self.current_date.clone() else {
            return Ok(());
        };
        let tz = cur.time_zone().clone();
        if self.by_hour.is_none() && self.by_day.is_none() {
            let new_date = add_days_safe(cur.date(), self.interval);
            self.current_date = new_date.and_then(|d| self.set_civil_date_with_start_time(d, &tz));
            return Ok(());
        }

        let rec_days = self.get_days();
        loop {
            self.charge_step("RRULE daily scan")?;
            if self.by_hour.is_some() {
                if cur.hour() == 23 {
                    let Some(d) = add_days_safe(cur.date(), self.interval - 1) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    let Ok(z) = CivilDateTime::from_parts(d, cur.time()).to_zoned_datetime(tz.clone()) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    cur = z;
                }
                let Ok(next) = cur.checked_add(SignedDuration::from_hours(1)) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur = next;
            } else {
                let Some(d) = add_days_safe(cur.date(), self.interval) else {
                    self.current_date = None;
                    return Ok(());
                };
                let Ok(z) = CivilDateTime::from_parts(d, cur.time()).to_zoned_datetime(tz.clone()) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur = z;
            }

            if cur.year() > self.limits.max_year || cur.timestamp().as_second() > DATE_UPPER_LIMIT {
                self.current_date = None;
                return Ok(());
            }

            let cur_month = cur.month();
            let cur_day = weekday_to_w(cur.weekday());
            let cur_hour = cur.hour();

            let day_ok = self.by_day.is_none() || rec_days.contains(&cur_day);
            let hour_ok = self.by_hour.as_ref().is_none_or(|hs| hs.contains(&cur_hour));
            let month_ok = self.by_month.as_ref().is_none_or(|ms| ms.contains(&cur_month));

            if day_ok && hour_ok && month_ok {
                self.current_date = Some(cur);
                return Ok(());
            }
        }
    }

    fn next_weekly(&mut self) -> Result<(), VObjectError> {
        let Some(mut cur) = self.current_date.clone() else {
            return Ok(());
        };
        let tz = cur.time_zone().clone();
        if self.by_hour.is_none() && self.by_day.is_none() {
            let new_date = self
                .interval
                .checked_mul(7)
                .and_then(|days| add_days_safe(cur.date(), days));
            self.current_date = new_date.and_then(|d| self.set_civil_date_with_start_time(d, &tz));
            return Ok(());
        }

        let rec_days = self.get_days();
        let first_day = self.week_start;

        loop {
            self.charge_step("RRULE weekly scan")?;
            if self.by_hour.is_some() {
                let Ok(next) = cur.checked_add(SignedDuration::from_hours(1)) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur = next;
            } else {
                let Some(d) = add_days_safe(cur.date(), 1) else {
                    self.current_date = None;
                    return Ok(());
                };
                let Some(z) = self.set_civil_date_with_start_time(d, &tz) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur = z;
            }

            let cur_day = weekday_to_w(cur.weekday());
            let cur_hour = cur.hour();

            if cur_day == first_day && (self.by_hour.is_none() || cur_hour == 0) {
                let Some(d) = (self.interval - 1)
                    .checked_mul(7)
                    .and_then(|days| add_days_safe(cur.date(), days))
                else {
                    self.current_date = None;
                    return Ok(());
                };
                let Ok(z) = CivilDateTime::from_parts(d, cur.time()).to_zoned_datetime(tz.clone()) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur = z;
            }

            if cur.year() > self.limits.max_year || cur.timestamp().as_second() > DATE_UPPER_LIMIT {
                self.current_date = None;
                return Ok(());
            }

            let cur_day_after = weekday_to_w(cur.weekday());
            let cur_hour_after = cur.hour();
            let day_ok = self.by_day.is_none() || rec_days.contains(&cur_day_after);
            let hour_ok = self
                .by_hour
                .as_ref()
                .is_none_or(|hs| hs.contains(&cur_hour_after));
            if day_ok && hour_ok {
                self.current_date = Some(cur);
                return Ok(());
            }
        }
    }

    fn next_monthly(&mut self) -> Result<(), VObjectError> {
        let Some(mut cur) = self.current_date.clone() else {
            return Ok(());
        };
        let tz = cur.time_zone().clone();
        let mut current_day = cur.day();
        let max_year = i32::from(self.limits.max_year);
        let interval_i32 = i32::try_from(self.interval).unwrap_or(i32::MAX);

        if self.by_month_day.is_none() && self.by_day.is_none() {
            let mut y = i32::from(cur.year());
            let mut m = i32::from(cur.month());
            loop {
                self.charge_step("RRULE monthly scan")?;
                let Some(total_m) = y
                    .checked_mul(12)
                    .and_then(|v| v.checked_add(m - 1))
                    .and_then(|v| v.checked_add(interval_i32))
                else {
                    self.current_date = None;
                    return Ok(());
                };
                y = total_m.div_euclid(12);
                m = total_m.rem_euclid(12) + 1;
                if y > max_year {
                    self.current_date = None;
                    return Ok(());
                }
                if let Ok(y16) = i16::try_from(y)
                    && let Ok(d) = Date::new(y16, m as i8, current_day)
                {
                    self.current_date = self.set_civil_date_with_start_time(d, &tz);
                    return Ok(());
                }
            }
        }

        let selected: i8 = loop {
            self.charge_step("RRULE monthly expansion")?;
            let occurrences = self.get_monthly_occurrences(cur.year(), cur.month());
            if let Some(&occ) = occurrences.iter().find(|&&d| d > current_day) {
                break occ;
            }
            let Some(total_m) = i32::from(cur.year())
                .checked_mul(12)
                .and_then(|v| v.checked_add(i32::from(cur.month()) - 1))
                .and_then(|v| v.checked_add(interval_i32))
            else {
                self.current_date = None;
                return Ok(());
            };
            let ny = total_m.div_euclid(12);
            let nm = total_m.rem_euclid(12) + 1;
            if ny > max_year {
                self.current_date = None;
                return Ok(());
            }
            let Ok(ny16) = i16::try_from(ny) else {
                self.current_date = None;
                return Ok(());
            };
            let Ok(d1) = Date::new(ny16, nm as i8, 1) else {
                self.current_date = None;
                return Ok(());
            };
            let Ok(z1) = CivilDateTime::from_parts(d1, cur.time()).to_zoned_datetime(tz.clone()) else {
                self.current_date = None;
                return Ok(());
            };
            cur = z1;
            current_day = 0;

            if let Some(ref until) = self.until
                && cur.timestamp() >= until.timestamp()
            {
                self.current_date = Some(cur);
                return Ok(());
            }
            if cur.year() > self.limits.max_year || cur.timestamp().as_second() > DATE_UPPER_LIMIT {
                self.current_date = None;
                return Ok(());
            }
        };

        let Ok(final_date) = Date::new(cur.year(), cur.month(), selected) else {
            self.current_date = None;
            return Ok(());
        };
        self.current_date = self.set_civil_date_with_start_time(final_date, &tz);
        Ok(())
    }

    fn next_yearly(&mut self) -> Result<(), VObjectError> {
        let Some(cur) = self.current_date.clone() else {
            return Ok(());
        };
        let tz = cur.time_zone().clone();
        let mut cur_month = cur.month();
        let mut cur_year = i32::from(cur.year());
        let mut cur_day = cur.day();
        let max_year = i32::from(self.limits.max_year);
        let interval_i32 = i32::try_from(self.interval).unwrap_or(i32::MAX);

        if self.by_month.is_none() {
            // Leap day Feb 29 handling.
            if cur_month == 2 && cur_day == 29 {
                let mut counter = 0i32;
                loop {
                    self.charge_step("RRULE leap-year scan")?;
                    counter = counter.saturating_add(1);
                    let Some(ny) = interval_i32
                        .checked_mul(counter)
                        .and_then(|delta| cur_year.checked_add(delta))
                    else {
                        self.current_date = None;
                        return Ok(());
                    };
                    if ny > max_year {
                        self.current_date = None;
                        return Ok(());
                    }
                    if let Ok(ny16) = i16::try_from(ny)
                        && let Ok(d) = Date::new(ny16, 2, 29)
                    {
                        self.current_date = self.set_civil_date_with_start_time(d, &tz);
                        return Ok(());
                    }
                }
            }

            if let Some(by_week_no) = self.by_week_no.clone() {
                let mut day_offsets: Vec<u8> = if let Some(ref by_day) = self.by_day {
                    by_day
                        .iter()
                        .filter_map(|d| split_byday(d).and_then(|(_, code)| day_code_to_w(code)))
                        .collect()
                } else {
                    vec![1]
                };
                day_offsets.sort_unstable();
                day_offsets.dedup();
                loop {
                    if cur_year > max_year {
                        self.current_date = None;
                        return Ok(());
                    }
                    let Ok(cy16) = i16::try_from(cur_year) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    let mut best: Option<ZonedDateTime> = None;
                    for &wn in &by_week_no {
                        for &dow in &day_offsets {
                            self.charge_step("RRULE yearly week scan")?;
                            if let Some(d) = iso_week_date(cy16, wn, dow)
                                && d.year() <= self.limits.max_year
                                && let Ok(z) =
                                    CivilDateTime::from_parts(d, cur.time()).to_zoned_datetime(tz.clone())
                                && z.timestamp() > cur.timestamp()
                                && best.as_ref().is_none_or(|b| z.timestamp() < b.timestamp())
                            {
                                best = Some(z);
                            }
                        }
                    }
                    if let Some(found) = best {
                        self.current_date = Some(found);
                        return Ok(());
                    }
                    let Some(ny) = cur_year.checked_add(interval_i32) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    cur_year = ny;
                }
            }

            if let Some(by_year_day) = self.by_year_day.clone() {
                let mut day_offsets: Vec<u8> = if let Some(ref by_day) = self.by_day {
                    by_day
                        .iter()
                        .filter_map(|d| split_byday(d).and_then(|(_, code)| day_code_to_iso_n(code)))
                        .collect()
                } else {
                    vec![1, 2, 3, 4, 5, 6, 7]
                };
                day_offsets.sort_unstable();
                day_offsets.dedup();
                loop {
                    if cur_year > max_year {
                        self.current_date = None;
                        return Ok(());
                    }
                    let Ok(cy16) = i16::try_from(cur_year) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    let mut best: Option<ZonedDateTime> = None;
                    for &yd in &by_year_day {
                        self.charge_step("RRULE yearly yearday scan")?;
                        let date_opt = if yd > 0 {
                            Date::new(cy16, 1, 1)
                                .ok()
                                .and_then(|jan1| add_days_safe(jan1, i64::from(yd - 1)))
                        } else {
                            Date::new(cy16, 12, 31)
                                .ok()
                                .and_then(|dec31| add_days_safe(dec31, i64::from(yd + 1)))
                        };
                        if let Some(d) = date_opt
                            && d.year() == cy16
                            && let Ok(z) =
                                CivilDateTime::from_parts(d, cur.time()).to_zoned_datetime(tz.clone())
                            && z.timestamp() > cur.timestamp()
                            && day_offsets.contains(&weekday_to_iso_n(z.weekday()))
                            && best.as_ref().is_none_or(|b| z.timestamp() < b.timestamp())
                        {
                            best = Some(z);
                        }
                    }
                    if let Some(found) = best {
                        self.current_date = Some(found);
                        return Ok(());
                    }
                    let Some(ny) = cur_year.checked_add(interval_i32) else {
                        self.current_date = None;
                        return Ok(());
                    };
                    cur_year = ny;
                }
            }

            let Some(ny) = cur_year.checked_add(interval_i32) else {
                self.current_date = None;
                return Ok(());
            };
            if ny > max_year {
                self.current_date = None;
                return Ok(());
            }
            self.current_date = i16::try_from(ny)
                .ok()
                .and_then(|ny16| Date::new(ny16, cur_month, cur_day).ok())
                .and_then(|d| self.set_civil_date_with_start_time(d, &tz));
            return Ok(());
        }

        // BYMONTH is set.
        let by_months = self.by_month.clone().unwrap_or_default();
        let mut advanced_to_new_month = false;

        if self.by_day.is_some() || self.by_month_day.is_some() {
            let selected: i8 = loop {
                self.charge_step("RRULE yearly expansion")?;
                let Ok(cy16) = i16::try_from(cur_year) else {
                    self.current_date = None;
                    return Ok(());
                };
                let occurrences = self.get_monthly_occurrences(cy16, cur_month);
                if let Some(&occ) = occurrences
                    .iter()
                    .find(|&&d| (d > cur_day || advanced_to_new_month) && by_months.contains(&cur_month))
                {
                    break occ;
                }
                cur_day = 1;
                advanced_to_new_month = true;
                loop {
                    self.charge_step("RRULE yearly month scan")?;
                    cur_month += 1;
                    if cur_month > 12 {
                        let Some(ny) = cur_year.checked_add(interval_i32) else {
                            self.current_date = None;
                            return Ok(());
                        };
                        cur_year = ny;
                        cur_month = 1;
                    }
                    if cur_year > max_year {
                        self.current_date = None;
                        return Ok(());
                    }
                    if by_months.contains(&cur_month) {
                        break;
                    }
                }
            };
            self.current_date = i16::try_from(cur_year)
                .ok()
                .and_then(|cy16| Date::new(cy16, cur_month, selected).ok())
                .and_then(|d| self.set_civil_date_with_start_time(d, &tz));
            return Ok(());
        }

        // BYMONTH only (no BYDAY / BYMONTHDAY).
        loop {
            self.charge_step("RRULE yearly month scan")?;
            cur_month += 1;
            if cur_month > 12 {
                let Some(ny) = cur_year.checked_add(interval_i32) else {
                    self.current_date = None;
                    return Ok(());
                };
                cur_year = ny;
                cur_month = 1;
            }
            if cur_year > max_year {
                self.current_date = None;
                return Ok(());
            }
            if by_months.contains(&cur_month) {
                break;
            }
        }
        self.current_date = i16::try_from(cur_year)
            .ok()
            .and_then(|cy16| Date::new(cy16, cur_month, cur_day).ok())
            .and_then(|d| self.set_civil_date_with_start_time(d, &tz));
        Ok(())
    }

    fn get_monthly_occurrences(&self, year: i16, month: i8) -> Vec<i8> {
        let Ok(first) = Date::new(year, month, 1) else {
            return Vec::new();
        };
        let days_in_month = first.days_in_month();

        let mut by_day_results: Vec<i8> = Vec::new();
        if let Some(ref by_day) = self.by_day {
            for spec in by_day {
                let Some((prefix, code)) = split_byday(spec) else {
                    continue;
                };
                let Some(target_w) = day_code_to_w(code) else {
                    continue;
                };
                let mut hits: Vec<i8> = Vec::new();
                for day in 1..=days_in_month {
                    if let Ok(d) = Date::new(year, month, day)
                        && weekday_to_w(d.weekday()) == target_w
                    {
                        hits.push(day);
                    }
                }
                if !prefix.is_empty() {
                    let offset = prefix.parse::<i32>().unwrap_or(0);
                    if offset > 0 {
                        if let Some(&d) = hits.get((offset - 1) as usize) {
                            by_day_results.push(d);
                        }
                    } else if offset < 0 {
                        let idx = hits.len() as i32 + offset;
                        if idx >= 0
                            && let Some(&d) = hits.get(idx as usize)
                        {
                            by_day_results.push(d);
                        }
                    }
                } else {
                    by_day_results.extend(hits);
                }
            }
        }

        let mut by_month_day_results: Vec<i8> = Vec::new();
        if let Some(ref by_md) = self.by_month_day {
            for &md in by_md {
                if md > days_in_month || md < -days_in_month || md == 0 {
                    continue;
                }
                if md > 0 {
                    by_month_day_results.push(md);
                } else {
                    by_month_day_results.push(days_in_month + 1 + md);
                }
            }
        }

        let mut result: Vec<i8> = match (self.by_month_day.is_some(), self.by_day.is_some()) {
            (true, true) => by_month_day_results
                .into_iter()
                .filter(|d| by_day_results.contains(d))
                .collect(),
            (true, false) => by_month_day_results,
            (false, true) => by_day_results,
            (false, false) => Vec::new(),
        };
        result.sort_unstable();
        result.dedup();

        let Some(ref set_pos) = self.by_set_pos else {
            return result;
        };
        let mut filtered = Vec::new();
        for &sp in set_pos {
            let idx = if sp < 0 {
                result.len() as i32 + sp as i32
            } else {
                sp as i32 - 1
            };
            if idx >= 0
                && let Some(&d) = result.get(idx as usize)
            {
                filtered.push(d);
            }
        }
        filtered.sort_unstable();
        filtered
    }

    fn get_days(&self) -> Vec<u8> {
        self.by_day
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .filter_map(|s| split_byday(s).and_then(|(_, code)| day_code_to_w(code)))
            .collect()
    }
}

/// Iterator over RFC 5545 `RDATE` occurrences matching `Sabre\VObject\Recur\RDateIterator`.
#[derive(Debug, Clone)]
pub struct RDateIterator {
    start_date: ZonedDateTime,
    current_date: ZonedDateTime,
    dates: Vec<String>,
    counter: usize,
}

impl RDateIterator {
    /// Creates an `RDateIterator` from a list of date strings and start date/time.
    #[must_use]
    pub fn new(dates: Vec<String>, start_date: ZonedDateTime) -> Self {
        Self {
            current_date: start_date.clone(),
            start_date,
            dates,
            counter: 0,
        }
    }

    /// Returns the current occurrence, or `None` if exhausted.
    #[must_use]
    pub fn current(&self) -> Option<ZonedDateTime> {
        if self.valid() {
            Some(self.current_date.clone())
        } else {
            None
        }
    }

    /// Returns the 0-based index of the current occurrence.
    #[must_use]
    pub const fn key(&self) -> usize {
        self.counter
    }

    /// Returns `true` if the iterator points at a valid occurrence.
    #[must_use]
    pub fn valid(&self) -> bool {
        self.counter <= self.dates.len()
    }

    /// Resets the iterator to `start_date`.
    pub fn rewind(&mut self) {
        self.current_date = self.start_date.clone();
        self.counter = 0;
    }

    /// Always returns `false` (an `RDATE` list is finite).
    #[must_use]
    pub const fn is_infinite(&self) -> bool {
        false
    }

    /// Advances to the next occurrence.
    pub fn advance(&mut self) -> Result<(), VObjectError> {
        self.counter += 1;
        if !self.valid() {
            return Ok(());
        }
        let raw = &self.dates[self.counter - 1];
        match DateTimeParser::parse(raw, Some(self.start_date.time_zone()))? {
            ParsedDateOrDuration::DateTime(z) => {
                self.current_date = z;
                Ok(())
            }
            ParsedDateOrDuration::Duration(_) => {
                Err(VObjectError::InvalidData(format!("Invalid RDATE value: {raw}")))
            }
        }
    }

    /// Fast-forwards until `current() >= dt`.
    pub fn fast_forward(&mut self, dt: &ZonedDateTime) -> Result<(), VObjectError> {
        while self.valid() && self.current_date.timestamp() < dt.timestamp() {
            self.advance()?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
enum InnerRecur {
    RRule(Box<RRuleIterator>),
    RDate(RDateIterator),
}

impl InnerRecur {
    fn rewind(&mut self) {
        match self {
            Self::RRule(r) => r.rewind(),
            Self::RDate(r) => r.rewind(),
        }
    }
    fn valid(&self) -> bool {
        match self {
            Self::RRule(r) => r.valid(),
            Self::RDate(r) => r.valid(),
        }
    }
    fn current(&self) -> Option<ZonedDateTime> {
        match self {
            Self::RRule(r) => r.current(),
            Self::RDate(r) => r.current(),
        }
    }
    fn advance(&mut self) -> Result<(), VObjectError> {
        match self {
            Self::RRule(r) => r.advance(),
            Self::RDate(r) => r.advance(),
        }
    }
    fn is_infinite(&self) -> bool {
        match self {
            Self::RRule(r) => r.is_infinite(),
            Self::RDate(r) => r.is_infinite(),
        }
    }
}

/// Iterator over recurring `VEVENT` instances with `EXDATE` and `RECURRENCE-ID` overrides.
///
/// Mirrors PHP's `Sabre\VObject\Recur\EventIterator`.
#[derive(Debug, Clone)]
pub struct EventIterator {
    time_zone: TimeZone,
    master_event: Component,
    overridden_events: Vec<Component>,
    overridden_index: BTreeMap<i64, Vec<usize>>,
    exceptions: HashSet<i64>,
    event_duration_secs: i64,
    recur: InnerRecur,
    counter: usize,
    steps_used: usize,
    current_date: Option<ZonedDateTime>,
    next_date: Option<ZonedDateTime>,
    current_override: Option<usize>,
    limits: Limits,
}

impl EventIterator {
    /// Creates an `EventIterator` for all `VEVENT`s matching `uid` in `calendar`.
    pub fn from_calendar(
        calendar: &Document,
        uid: &str,
        reference_tz: Option<&TimeZone>,
        limits: Limits,
    ) -> Result<Self, VObjectError> {
        let events: Vec<Component> = calendar.get_by_uid(uid).into_iter().cloned().collect();
        if events.is_empty() {
            return Err(VObjectError::InvalidArgument(format!(
                "This VCALENDAR did not have an event with UID: {uid}"
            )));
        }
        Self::from_events(events, Some(&calendar.root), reference_tz, limits)
    }

    /// Creates an `EventIterator` from a list of `VEVENT` components (master + overrides).
    pub fn from_events(
        events: Vec<Component>,
        vcalendar: Option<&Component>,
        reference_tz: Option<&TimeZone>,
        limits: Limits,
    ) -> Result<Self, VObjectError> {
        let tz = reference_tz.cloned().unwrap_or(TimeZone::UTC);
        let mut master: Option<Component> = None;
        let mut overrides: Vec<Component> = Vec::new();
        let mut exceptions: HashSet<i64> = HashSet::new();

        for ev in events {
            if let Some(recur_id) = ev.first_property("RECURRENCE-ID") {
                if let Some(dt) = recur_id.get_datetime(Some(&tz), vcalendar)? {
                    exceptions.insert(dt.timestamp().as_second());
                }
                overrides.push(ev);
            } else {
                master = Some(ev);
            }
        }

        let master_event = match master {
            Some(m) => m,
            None => {
                if overrides.is_empty() {
                    return Err(VObjectError::InvalidArgument(
                        "No VEVENT provided to EventIterator".to_owned(),
                    ));
                }
                overrides.remove(0)
            }
        };

        let dtstart_prop = master_event
            .first_property("DTSTART")
            .ok_or_else(|| VObjectError::InvalidData("VEVENT is missing DTSTART property".to_owned()))?;
        let start_date = dtstart_prop
            .get_datetime(Some(&tz), vcalendar)?
            .ok_or_else(|| VObjectError::InvalidData("empty DTSTART".to_owned()))?;
        let all_day = !dtstart_prop.has_time();

        for exdate in master_event.select_properties("EXDATE") {
            for dt in exdate.get_datetimes(Some(&tz), vcalendar)? {
                exceptions.insert(dt.timestamp().as_second());
            }
        }

        let event_duration_secs = if let Some(dtend) = master_event.first_property("DTEND") {
            let end = dtend
                .get_datetime(Some(&tz), vcalendar)?
                .ok_or_else(|| VObjectError::InvalidData("empty DTEND".to_owned()))?;
            end.timestamp().as_second() - start_date.timestamp().as_second()
        } else if let Some(dur_prop) = master_event.first_property("DURATION") {
            let dur = dur_prop.get_duration()?;
            let end = dur.add_to_zoned(&start_date)?;
            end.timestamp().as_second() - start_date.timestamp().as_second()
        } else if all_day {
            86_400
        } else {
            0
        };

        let recur = if !master_event.select_properties("RDATE").is_empty() {
            let mut rdate_vals = Vec::new();
            for rd in master_event.select_properties("RDATE") {
                rdate_vals.extend(rd.parts());
            }
            InnerRecur::RDate(RDateIterator::new(rdate_vals, start_date.clone()))
        } else if let Some(rrule_prop) = master_event.first_property("RRULE") {
            let rr = if let Some(parts) = rrule_prop.as_recur_parts() {
                RRuleIterator::from_parts(parts, start_date.clone(), limits)?
            } else {
                RRuleIterator::from_str(&rrule_prop.value_string(), start_date.clone(), limits)?
            };
            InnerRecur::RRule(Box::new(rr))
        } else {
            InnerRecur::RRule(Box::new(RRuleIterator::from_str(
                "FREQ=DAILY;COUNT=1",
                start_date.clone(),
                limits,
            )?))
        };

        let mut it = Self {
            time_zone: tz,
            master_event,
            overridden_events: overrides,
            overridden_index: BTreeMap::new(),
            exceptions,
            event_duration_secs,
            recur,
            counter: 0,
            steps_used: 0,
            current_date: None,
            next_date: None,
            current_override: None,
            limits,
        };
        it.rewind(vcalendar)?;
        if !it.valid()? {
            return Err(VObjectError::NoInstances(
                "This recurrence rule does not generate any valid instances".to_owned(),
            ));
        }
        Ok(it)
    }

    /// Rewinds the iterator to the first valid instance.
    pub fn rewind(&mut self, vcalendar: Option<&Component>) -> Result<(), VObjectError> {
        self.recur.rewind();
        self.overridden_index.clear();
        for (idx, ev) in self.overridden_events.iter().enumerate() {
            if let Some(dtstart) = ev.first_property("DTSTART")
                && let Some(dt) = dtstart.get_datetime(Some(&self.time_zone), vcalendar)?
            {
                self.overridden_index
                    .entry(dt.timestamp().as_second())
                    .or_default()
                    .push(idx);
            }
        }
        self.counter = 0;
        self.steps_used = 0;
        self.current_override = None;
        self.next_date = None;
        self.advance(vcalendar)
    }

    fn charge_step(&mut self, context: &str) -> Result<(), VObjectError> {
        self.steps_used = self.steps_used.saturating_add(1);
        let inner_steps = match &self.recur {
            InnerRecur::RRule(rr) => rr.steps_used,
            InnerRecur::RDate(_) => 0,
        };
        if self.steps_used.saturating_add(inner_steps) > self.limits.max_rrule_steps {
            return Err(VObjectError::LimitExceeded {
                limit: "max_rrule_steps",
                detail: format!("{context} exceeded {} steps", self.limits.max_rrule_steps),
            });
        }
        Ok(())
    }

    /// Returns `true` if the iterator currently points to a valid instance, enforcing
    /// `limits.max_recurrences`.
    pub fn valid(&self) -> Result<bool, VObjectError> {
        if self.counter > self.limits.max_recurrences {
            return Err(VObjectError::MaxInstancesExceeded(self.limits.max_recurrences));
        }
        Ok(self.current_date.is_some())
    }

    /// Returns the start date/time of the current instance.
    #[must_use]
    pub fn dt_start(&self) -> Option<ZonedDateTime> {
        self.current_date.clone()
    }

    /// Returns the end date/time of the current instance.
    pub fn dt_end(&self, vcalendar: Option<&Component>) -> Result<Option<ZonedDateTime>, VObjectError> {
        if !self.valid()? {
            return Ok(None);
        }
        if let Some(idx) = self.current_override
            && let Some(dtend) = self.overridden_events[idx].first_property("DTEND")
        {
            return dtend.get_datetime(Some(&self.time_zone), vcalendar);
        }
        let Some(ref cur) = self.current_date else {
            return Ok(None);
        };
        let end = cur
            .checked_add(SignedDuration::from_secs(self.event_duration_secs))
            .map_err(|e| VObjectError::InvalidData(format!("DTEND overflow: {e}")))?;
        Ok(Some(end))
    }

    /// Returns the `VEVENT` component for the current instance (with `RECURRENCE-ID`, `DTSTART`,
    /// and `DTEND` updated, and recurrence properties stripped).
    pub fn event_object(&self, vcalendar: Option<&Component>) -> Result<Component, VObjectError> {
        if let Some(idx) = self.current_override {
            return Ok(self.overridden_events[idx].clone());
        }
        let mut ev = self.master_event.clone();
        ev.remove("RRULE");
        ev.remove("EXDATE");
        ev.remove("RDATE");
        ev.remove("EXRULE");
        ev.remove("RECURRENCE-ID");

        let start = self
            .dt_start()
            .ok_or_else(|| VObjectError::InvalidData("EventIterator has no current instance".to_owned()))?;
        let end = self.dt_end(vcalendar)?;

        if let Some(dtstart) = ev.first_property_mut("DTSTART") {
            let floating = dtstart.is_floating();
            dtstart.set_datetimes(std::slice::from_ref(&start), floating);
        }
        if let (Some(dtend), Some(end_dt)) = (ev.first_property_mut("DTEND"), end) {
            let floating = dtend.is_floating();
            dtend.set_datetimes(&[end_dt], floating);
        }
        if let Some(dtstart) = ev.first_property("DTSTART") {
            let mut recur_id = dtstart.clone();
            recur_id.name = "RECURRENCE-ID".to_owned();
            ev.add_property(recur_id);
        }
        Ok(ev)
    }

    /// Advances to the next event instance.
    pub fn advance(&mut self, vcalendar: Option<&Component>) -> Result<(), VObjectError> {
        self.current_override = None;
        self.counter += 1;

        let next_date = if let Some(saved) = self.next_date.take() {
            Some(saved)
        } else {
            let mut candidate = None;
            while self.recur.valid() {
                self.charge_step("EventIterator exception scan")?;
                let d = self.recur.current();
                if let InnerRecur::RRule(ref mut rr) = self.recur {
                    rr.limits.max_rrule_steps = self.limits.max_rrule_steps.saturating_sub(self.steps_used);
                }
                self.recur.advance()?;
                if let Some(dt) = d
                    && !self.exceptions.contains(&dt.timestamp().as_second())
                {
                    candidate = Some(dt);
                    break;
                }
            }
            candidate
        };

        // Check if an overridden event has an earlier timestamp than next_date.
        if let Some((&earliest_ts, _)) = self.overridden_index.iter().next() {
            let override_wins = match &next_date {
                None => true,
                Some(nd) => earliest_ts < nd.timestamp().as_second(),
            };
            if override_wins
                && let Some(mut list) = self.overridden_index.remove(&earliest_ts)
                && let Some(idx) = list.pop()
            {
                if !list.is_empty() {
                    self.overridden_index.insert(earliest_ts, list);
                }
                self.current_override = Some(idx);
                self.next_date = next_date;
                self.current_date = self.overridden_events[idx]
                    .first_property("DTSTART")
                    .map(|p| p.get_datetime(Some(&self.time_zone), vcalendar))
                    .transpose()?
                    .flatten();
                return Ok(());
            }
        }

        self.current_date = next_date;
        Ok(())
    }

    /// Fast-forwards until `dt_end() > target`, bounded by `max_rrule_steps`.
    pub fn fast_forward(
        &mut self,
        target: &ZonedDateTime,
        vcalendar: Option<&Component>,
    ) -> Result<(), VObjectError> {
        while self.valid()? {
            if let Some(end) = self.dt_end(vcalendar)?
                && end.timestamp() <= target.timestamp()
            {
                self.charge_step("EventIterator fast_forward")?;
                self.advance(vcalendar)?;
                continue;
            }
            break;
        }
        Ok(())
    }

    /// Returns `true` if the underlying recurrence rule is infinite.
    #[must_use]
    pub fn is_infinite(&self) -> bool {
        self.recur.is_infinite()
    }
}

/// Expands all events in a `VCALENDAR` within `[start, end)`, stripping `VTIMEZONE`s and
/// normalizing all date-times to UTC.
///
/// Mirrors PHP's `VCalendar::expand($start, $end, $timeZone)`.
pub fn expand_vcalendar(
    calendar: &Document,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
    reference_tz: Option<&TimeZone>,
    limits: Limits,
) -> Result<Document, VObjectError> {
    if !calendar.is_vcalendar() {
        return Err(VObjectError::InvalidArgument(
            "expand requires a VCALENDAR document".to_owned(),
        ));
    }
    let tz = reference_tz.cloned().unwrap_or(TimeZone::UTC);
    let mut new_children: Vec<Child> = Vec::new();
    let mut recurring_order: Vec<String> = Vec::new();
    let mut recurring_map: BTreeMap<String, Vec<Component>> = BTreeMap::new();
    let mut total_instances = 0usize;
    let mut total_props = 0usize;
    let mut total_bytes = 0usize;

    for child in calendar.root.children_grouped_order() {
        match child {
            Child::Property(p) if p.name != "PRODID" => {
                total_props = total_props.saturating_add(1);
                total_bytes = total_bytes.saturating_add(crate::util::estimate_property_bytes(p));
                if total_props > limits.max_properties {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_properties",
                        detail: format!("expanded calendar exceeded {} properties", limits.max_properties),
                    });
                }
                if total_bytes > limits.max_input_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_input_bytes",
                        detail: format!("expanded calendar exceeded {} bytes", limits.max_input_bytes),
                    });
                }
                new_children.push(Child::Property(p.clone()));
            }
            Child::Component(c) if c.name != "VTIMEZONE" => {
                if c.name == "VEVENT"
                    && (c.first_property("RECURRENCE-ID").is_some()
                        || c.first_property("RRULE").is_some()
                        || c.first_property("RDATE").is_some())
                {
                    let uid = c
                        .first_property("UID")
                        .map(Property::value_string)
                        .unwrap_or_default();
                    if uid.is_empty() {
                        return Err(VObjectError::InvalidData(
                            "Every VEVENT object must have a UID property".to_owned(),
                        ));
                    }
                    if !recurring_map.contains_key(&uid) {
                        recurring_order.push(uid.clone());
                    }
                    recurring_map.entry(uid).or_default().push(c.clone());
                } else if c.name == "VEVENT"
                    && vevent_is_in_time_range(c, Some(&calendar.root), start, end, limits)?
                {
                    total_instances += 1;
                    if total_instances > limits.max_recurrences {
                        return Err(VObjectError::MaxInstancesExceeded(limits.max_recurrences));
                    }
                    total_props = total_props.saturating_add(count_component_properties(c));
                    total_bytes = total_bytes.saturating_add(estimate_component_bytes(c));
                    if total_props > limits.max_properties {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_properties",
                            detail: format!(
                                "expanded calendar exceeded {} properties",
                                limits.max_properties
                            ),
                        });
                    }
                    if total_bytes > limits.max_input_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_input_bytes",
                            detail: format!("expanded calendar exceeded {} bytes", limits.max_input_bytes),
                        });
                    }
                    let mut cloned = c.clone();
                    strip_timezones(&mut cloned, &tz, Some(&calendar.root))?;
                    new_children.push(Child::Component(cloned));
                }
            }
            _ => {}
        }
    }

    for uid in recurring_order {
        let Some(events) = recurring_map.remove(&uid) else {
            continue;
        };
        let mut it = match EventIterator::from_events(events, Some(&calendar.root), Some(&tz), limits) {
            Ok(it) => it,
            Err(VObjectError::NoInstances(_)) => continue,
            Err(e) => return Err(e),
        };
        it.fast_forward(start, Some(&calendar.root))?;
        while it.valid()? {
            let Some(ev_start) = it.dt_start() else {
                break;
            };
            if ev_start.timestamp() >= end.timestamp() {
                break;
            }
            if let Some(ev_end) = it.dt_end(Some(&calendar.root))?
                && ev_end.timestamp() > start.timestamp()
            {
                total_instances += 1;
                if total_instances > limits.max_recurrences {
                    return Err(VObjectError::MaxInstancesExceeded(limits.max_recurrences));
                }
                let src = match it.current_override {
                    Some(idx) => &it.overridden_events[idx],
                    None => &it.master_event,
                };
                total_props = total_props.saturating_add(count_component_properties(src));
                total_bytes = total_bytes.saturating_add(estimate_component_bytes(src));
                if total_props > limits.max_properties {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_properties",
                        detail: format!("expanded calendar exceeded {} properties", limits.max_properties),
                    });
                }
                if total_bytes > limits.max_input_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_input_bytes",
                        detail: format!("expanded calendar exceeded {} bytes", limits.max_input_bytes),
                    });
                }
                let mut ev = it.event_object(Some(&calendar.root))?;
                strip_timezones(&mut ev, &tz, Some(&calendar.root))?;
                new_children.push(Child::Component(ev));
            }
            it.advance(Some(&calendar.root))?;
        }
    }

    // Build resulting VCalendar with defaults (`VERSION`, `PRODID`, `CALSCALE`) not overwritten
    // by copied properties (matching `new VCalendar($newChildren)`).
    let mut out = Document::new_vcalendar_empty();
    let has_version = new_children
        .iter()
        .any(|c| matches!(c, Child::Property(p) if p.name == "VERSION"));
    let has_calscale = new_children
        .iter()
        .any(|c| matches!(c, Child::Property(p) if p.name == "CALSCALE"));
    if !has_version {
        out.root
            .add_property(Property::new("VERSION", "2.0", ValueType::FlatText));
    }
    out.root.add_property(Property::new(
        "PRODID",
        crate::util::DEFAULT_PRODID,
        ValueType::FlatText,
    ));
    if !has_calscale {
        out.root
            .add_property(Property::new("CALSCALE", "GREGORIAN", ValueType::FlatText));
    }
    for ch in new_children {
        out.root.add_child(ch);
    }
    Ok(out)
}

fn strip_timezones(
    comp: &mut Component,
    ref_tz: &TimeZone,
    vcalendar: Option<&Component>,
) -> Result<(), VObjectError> {
    for child in &mut comp.children {
        match child {
            Child::Property(p) if matches!(p.value_type, ValueType::DateTime) && p.has_time() => {
                let mut dts = p.get_datetimes(Some(ref_tz), vcalendar)?;
                if let Some(first) = dts.first_mut() {
                    *first = first.with_time_zone(TimeZone::UTC);
                }
                p.set_datetimes(&dts, false);
            }
            Child::Component(sub) => {
                strip_timezones(sub, ref_tz, vcalendar)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Checks whether a `VEVENT` falls within `[start, end)`.
///
/// Mirrors PHP's `Component\VEvent::isInTimeRange($start, $end)`.
pub fn vevent_is_in_time_range(
    vevent: &Component,
    vcalendar: Option<&Component>,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
    limits: Limits,
) -> Result<bool, VObjectError> {
    if vevent.first_property("RRULE").is_some() || vevent.first_property("RDATE").is_some() {
        let mut it = match EventIterator::from_events(
            vec![vevent.clone()],
            vcalendar,
            Some(start.time_zone()),
            limits,
        ) {
            Ok(it) => it,
            Err(VObjectError::NoInstances(_)) => return Ok(false),
            Err(e) => return Err(e),
        };
        it.fast_forward(start, vcalendar)?;
        if !it.valid()? {
            return Ok(false);
        }
        let Some(s) = it.dt_start() else {
            return Ok(false);
        };
        let Some(e) = it.dt_end(vcalendar)? else {
            return Ok(false);
        };
        return Ok(s.timestamp() < end.timestamp() && e.timestamp() > start.timestamp());
    }

    let dtstart = vevent
        .first_property("DTSTART")
        .ok_or_else(|| VObjectError::InvalidData("VEVENT missing DTSTART".to_owned()))?;
    let eff_start = dtstart
        .get_datetime(Some(start.time_zone()), vcalendar)?
        .ok_or_else(|| VObjectError::InvalidData("empty DTSTART".to_owned()))?;
    let eff_end = if let Some(dtend) = vevent.first_property("DTEND") {
        dtend
            .get_datetime(Some(end.time_zone()), vcalendar)?
            .ok_or_else(|| VObjectError::InvalidData("empty DTEND".to_owned()))?
    } else if let Some(dur_prop) = vevent.first_property("DURATION") {
        dur_prop.get_duration()?.add_to_zoned(&eff_start)?
    } else if !dtstart.has_time() {
        eff_start
            .checked_add(jiff::Span::new().days(1))
            .map_err(|e| VObjectError::InvalidData(e.to_string()))?
    } else {
        eff_start.clone()
    };

    Ok(start.timestamp() < eff_end.timestamp() && end.timestamp() > eff_start.timestamp())
}

/// Checks whether a `VTODO` falls within `[start, end)`.
///
/// Mirrors PHP's `Component\VTodo::isInTimeRange($start, $end)`.
pub fn vtodo_is_in_time_range(
    vtodo: &Component,
    vcalendar: Option<&Component>,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
) -> Result<bool, VObjectError> {
    let dtstart = vtodo
        .first_property("DTSTART")
        .map(|p| p.get_datetime(None, vcalendar))
        .transpose()?
        .flatten();
    let duration = vtodo
        .first_property("DURATION")
        .map(Property::get_duration)
        .transpose()?;
    let due = vtodo
        .first_property("DUE")
        .map(|p| p.get_datetime(None, vcalendar))
        .transpose()?
        .flatten();
    let completed = vtodo
        .first_property("COMPLETED")
        .map(|p| p.get_datetime(None, vcalendar))
        .transpose()?
        .flatten();
    let created = vtodo
        .first_property("CREATED")
        .map(|p| p.get_datetime(None, vcalendar))
        .transpose()?
        .flatten();

    let s = start.timestamp();
    let e = end.timestamp();

    if let Some(ds) = dtstart {
        if let Some(dur) = duration {
            let eff_end = dur.add_to_zoned(&ds)?;
            return Ok(s <= eff_end.timestamp() && e > ds.timestamp());
        }
        if let Some(du) = due {
            return Ok(
                (s < du.timestamp() || s <= ds.timestamp()) && (e > ds.timestamp() || e >= du.timestamp())
            );
        }
        return Ok(s <= ds.timestamp() && e > ds.timestamp());
    }
    if let Some(du) = due {
        return Ok(s < du.timestamp() && e >= du.timestamp());
    }
    if let (Some(comp), Some(cr)) = (&completed, &created) {
        return Ok(
            (s <= cr.timestamp() || s <= comp.timestamp()) && (e >= cr.timestamp() || e >= comp.timestamp())
        );
    }
    if let Some(comp) = completed {
        return Ok(s <= comp.timestamp() && e >= comp.timestamp());
    }
    if let Some(cr) = created {
        return Ok(e > cr.timestamp());
    }
    Ok(true)
}

/// Checks whether a `VJOURNAL` falls within `[start, end)`.
///
/// Mirrors PHP's `Component\VJournal::isInTimeRange($start, $end)`.
pub fn vjournal_is_in_time_range(
    vjournal: &Component,
    vcalendar: Option<&Component>,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
) -> Result<bool, VObjectError> {
    let Some(dtstart_prop) = vjournal.first_property("DTSTART") else {
        return Ok(false);
    };
    let Some(ds) = dtstart_prop.get_datetime(None, vcalendar)? else {
        return Ok(false);
    };
    let eff_end = if !dtstart_prop.has_time() {
        ds.checked_add(jiff::Span::new().days(1))
            .map_err(|e| VObjectError::InvalidData(e.to_string()))?
    } else {
        ds.clone()
    };
    Ok(start.timestamp() <= eff_end.timestamp() && end.timestamp() > ds.timestamp())
}

/// Checks whether a `VALARM` triggers within `[start, end)`.
///
/// Mirrors PHP's `Component\VAlarm::isInTimeRange($start, $end)`.
pub fn valarm_is_in_time_range(
    valarm: &Component,
    parent: Option<&Component>,
    vcalendar: Option<&Component>,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
    limits: Limits,
) -> Result<bool, VObjectError> {
    let trigger = valarm.effective_trigger_time(parent, vcalendar)?;
    if let Some(dur_prop) = valarm.first_property("DURATION") {
        let dur = dur_prop.get_duration()?;
        let repeat = valarm
            .first_property("REPEAT")
            .and_then(|p| p.value_string().parse::<usize>().ok())
            .filter(|&r| r > 0)
            .unwrap_or(1)
            .min(limits.max_recurrences);
        let mut cur = trigger;
        for _ in 0..=repeat {
            if start.timestamp() <= cur.timestamp() && end.timestamp() > cur.timestamp() {
                return Ok(true);
            }
            cur = dur.add_to_zoned(&cur)?;
        }
        return Ok(false);
    }
    Ok(start.timestamp() <= trigger.timestamp() && end.timestamp() > trigger.timestamp())
}

/// Checks whether a `VAVAILABILITY` component overlaps `[start, end)`.
///
/// Mirrors PHP's `Component\VAvailability::isInTimeRange($start, $end)`.
pub fn vavailability_is_in_time_range(
    vavail: &Component,
    vcalendar: Option<&Component>,
    start: &ZonedDateTime,
    end: &ZonedDateTime,
) -> Result<bool, VObjectError> {
    let (eff_start, eff_end) = vavail.effective_start_end(vcalendar)?;
    let cond1 = match (&eff_start, &eff_end) {
        (None, _) => true,
        (Some(_), Some(ee)) => start.timestamp() < ee.timestamp(),
        (Some(_), None) => true,
    };
    let cond2 = match (&eff_end, &eff_start) {
        (None, _) => true,
        (Some(_), Some(es)) => end.timestamp() > es.timestamp(),
        (Some(_), None) => true,
    };
    Ok(cond1 && cond2)
}

fn add_days_safe(date: Date, days: i64) -> Option<Date> {
    let span = jiff::Span::new().try_days(days).ok()?;
    date.checked_add(span).ok()
}

fn split_byday(s: &str) -> Option<(&str, &str)> {
    if !s.is_ascii() || s.len() < 2 {
        return None;
    }
    Some((&s[..s.len() - 2], &s[s.len() - 2..]))
}

fn is_valid_byday_part(s: &str) -> bool {
    let Some((prefix, code)) = split_byday(s) else {
        return false;
    };
    if day_code_to_w(code).is_none() {
        return false;
    }
    if prefix.is_empty() {
        return true;
    }
    let digits = prefix
        .strip_prefix('+')
        .or_else(|| prefix.strip_prefix('-'))
        .unwrap_or(prefix);
    digits.len() == 1 && matches!(digits.as_bytes()[0], b'1'..=b'5')
}

fn day_code_to_w(code: &str) -> Option<u8> {
    match code {
        "SU" => Some(0),
        "MO" => Some(1),
        "TU" => Some(2),
        "WE" => Some(3),
        "TH" => Some(4),
        "FR" => Some(5),
        "SA" => Some(6),
        _ => None,
    }
}

fn day_code_to_iso_n(code: &str) -> Option<u8> {
    match code {
        "MO" => Some(1),
        "TU" => Some(2),
        "WE" => Some(3),
        "TH" => Some(4),
        "FR" => Some(5),
        "SA" => Some(6),
        "SU" => Some(7),
        _ => None,
    }
}

fn weekday_to_w(wd: Weekday) -> u8 {
    match wd {
        Weekday::Sunday => 0,
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
    }
}

fn weekday_to_iso_n(wd: Weekday) -> u8 {
    match wd {
        Weekday::Monday => 1,
        Weekday::Tuesday => 2,
        Weekday::Wednesday => 3,
        Weekday::Thursday => 4,
        Weekday::Friday => 5,
        Weekday::Saturday => 6,
        Weekday::Sunday => 7,
    }
}

fn iso_week_date(year: i16, week_no: i8, day_w: u8) -> Option<Date> {
    // Match PHP DateTimeImmutable::setISODate($year, $week, $day) where $day is 0=Sun..6=Sat
    // (note: PHP setISODate treats 0 as Sunday of previous week, 1=Mon..7=Sun).
    let jan4 = Date::new(year, 1, 4).ok()?;
    let jan4_iso = weekday_to_iso_n(jan4.weekday()) as i64;
    let week1_mon = jan4.checked_sub(jiff::Span::new().days(jan4_iso - 1)).ok()?;
    let week = if week_no > 0 {
        week_no as i64
    } else {
        // Negative week number from end of ISO year.
        let dec28 = Date::new(year, 12, 28).ok()?;
        let total_weeks = dec28.iso_week_date().week() as i64;
        total_weeks + 1 + week_no as i64
    };
    let day_offset = (week - 1) * 7 + (day_w as i64 - 1);
    week1_mon.checked_add(jiff::Span::new().days(day_offset)).ok()
}
