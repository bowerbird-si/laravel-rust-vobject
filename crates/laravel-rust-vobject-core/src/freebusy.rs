//! Free-busy timeline data and generator matching `Sabre\VObject\FreeBusyData` and
//! `Sabre\VObject\FreeBusyGenerator`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::BTreeMap;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp, ZonedDateTime};

use crate::datetime::DateTimeParser;
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Component, Document, Property, ValueType};
use crate::recur::{EventIterator, RRuleIterator};
use crate::util::now_utc_ical;

/// A single slot in a [`FreeBusyData`] timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreeBusySlot {
    /// Start Unix timestamp in seconds.
    pub start: i64,
    /// End Unix timestamp in seconds.
    pub end: i64,
    /// Slot type: `"FREE"`, `"BUSY"`, `"BUSY-TENTATIVE"`, or `"BUSY-UNAVAILABLE"`.
    pub fb_type: String,
}

/// Manages merged/split free-busy intervals over `[start, end]` using an `O(log N)` ordered map.
///
/// Mirrors PHP's `Sabre\VObject\FreeBusyData`.
#[derive(Debug, Clone)]
pub struct FreeBusyData {
    start: i64,
    end: i64,
    /// Map of `slot.start -> (slot.end, slot.fb_type)` covering `[start, end]` without overlaps.
    slots: BTreeMap<i64, (i64, String)>,
}

impl FreeBusyData {
    /// Creates a new timeline initialized to `"FREE"` across `[start, end]`.
    #[must_use]
    pub fn new(start: i64, end: i64) -> Self {
        let mut slots = BTreeMap::new();
        slots.insert(start, (end, "FREE".to_owned()));
        Self { start, end, slots }
    }

    /// Inserts a busy/free interval `[start, end]` of `fb_type`, splitting or merging adjacent
    /// slots identically to PHP `FreeBusyData::add()`.
    pub fn add(&mut self, start: i64, end: i64, fb_type: &str) {
        let _ = self.add_bounded(start, end, fb_type, usize::MAX);
    }

    /// Inserts a busy/free interval `[start, end]` of `fb_type`, returning
    /// [`VObjectError::LimitExceeded`] atomically (without mutating existing slots) if the timeline
    /// would exceed `max_slots` intervals. Zero-duration intervals (`start == end`) are a no-op.
    pub fn add_bounded(
        &mut self,
        mut start: i64,
        mut end: i64,
        fb_type: &str,
        max_slots: usize,
    ) -> Result<(), VObjectError> {
        if start > self.end || end < self.start || self.slots.is_empty() || start >= end {
            return Ok(());
        }
        if start < self.start {
            start = self.start;
        }
        if end > self.end {
            end = self.end;
        }
        if start >= end {
            return Ok(());
        }

        // Collect all existing intervals overlapping `[start, end]` in O(log N + k).
        let mut affected: Vec<(i64, i64, String)> = Vec::new();
        if let Some((&prev_s, (prev_e, prev_t))) = self.slots.range(..=start).next_back()
            && *prev_e >= start
        {
            affected.push((prev_s, *prev_e, prev_t.clone()));
        }
        for (&s, (e, t)) in self.slots.range(start..=end) {
            if affected.first().is_none_or(|&(ps, _, _)| ps != s) {
                affected.push((s, *e, t.clone()));
            }
        }
        if affected.is_empty() {
            return Ok(());
        }

        let first = affected[0].clone();
        let last = affected[affected.len() - 1].clone();

        // Compute new fragments & final size BEFORE mutating `self.slots` so capacity errors are atomic.
        let mut new_s = start;
        let mut new_e = end;
        let left_frag = if first.0 < start {
            if first.2 == fb_type {
                new_s = first.0;
                None
            } else {
                Some((first.0, start, first.2))
            }
        } else {
            None
        };
        let right_frag = if last.1 > end {
            if last.2 == fb_type {
                new_e = last.1;
                None
            } else {
                Some((end, last.1, last.2))
            }
        } else {
            None
        };

        let left_merge = if left_frag.is_none() {
            self.slots
                .range(..new_s)
                .next_back()
                .filter(|(_, (le, lt))| *le == new_s && lt == fb_type)
                .map(|(&ls, _)| ls)
        } else {
            None
        };
        if let Some(ls) = left_merge {
            new_s = ls;
        }
        let right_merge = if right_frag.is_none() {
            self.slots
                .range(new_e..)
                .next()
                .filter(|(rs, (_, rt))| **rs == new_e && rt == fb_type)
                .map(|(&rs, (re, _))| (rs, *re))
        } else {
            None
        };
        if let Some((_, re)) = right_merge {
            new_e = re;
        }

        let removed_count =
            affected.len() + usize::from(left_merge.is_some()) + usize::from(right_merge.is_some());
        let added_count = 1 + usize::from(left_frag.is_some()) + usize::from(right_frag.is_some());
        let final_len = self
            .slots
            .len()
            .saturating_sub(removed_count)
            .saturating_add(added_count);
        if final_len > max_slots {
            return Err(VObjectError::LimitExceeded {
                limit: "max_properties",
                detail: format!("free-busy timeline exceeded {max_slots} intervals"),
            });
        }

        for (s, _, _) in &affected {
            self.slots.remove(s);
        }
        if let Some(ls) = left_merge {
            self.slots.remove(&ls);
        }
        if let Some((rs, _)) = right_merge {
            self.slots.remove(&rs);
        }
        if let Some((s, e, t)) = left_frag {
            self.slots.insert(s, (e, t));
        }
        if let Some((s, e, t)) = right_frag {
            self.slots.insert(s, (e, t));
        }
        self.slots.insert(new_s, (new_e, fb_type.to_owned()));
        Ok(())
    }

    /// Returns the timeline slots in ascending start order.
    #[must_use]
    pub fn data(&self) -> Vec<FreeBusySlot> {
        self.slots
            .iter()
            .map(|(&start, (end, fb_type))| FreeBusySlot {
                start,
                end: *end,
                fb_type: fb_type.clone(),
            })
            .collect()
    }
}

/// Generates a `VFREEBUSY` report wrapped in a `VCALENDAR` from `VEVENT`, `VFREEBUSY`, and
/// optional `VAVAILABILITY` documents.
///
/// Mirrors PHP's `Sabre\VObject\FreeBusyGenerator`.
#[derive(Debug, Clone)]
pub struct FreeBusyGenerator {
    objects: Vec<Document>,
    start: ZonedDateTime,
    end: ZonedDateTime,
    base_object: Option<Document>,
    time_zone: TimeZone,
    vavailability: Option<Document>,
    limits: Limits,
}

impl FreeBusyGenerator {
    /// Creates a new `FreeBusyGenerator` for `[start, end]`, defaulting to `[min_year-01-01,
    /// max_year-01-01]` UTC when omitted.
    pub fn new(
        start: Option<ZonedDateTime>,
        end: Option<ZonedDateTime>,
        objects: Vec<Document>,
        time_zone: Option<TimeZone>,
        limits: Limits,
    ) -> Result<Self, VObjectError> {
        let start = match start {
            Some(s) => s,
            None => Date::new(limits.min_year, 1, 1)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?
                .to_zoned_datetime(TimeZone::UTC)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?,
        };
        let end = match end {
            Some(e) => e,
            None => Date::new(limits.max_year, 1, 1)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?
                .to_zoned_datetime(TimeZone::UTC)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?,
        };
        Ok(Self {
            objects,
            start,
            end,
            base_object: None,
            time_zone: time_zone.unwrap_or(TimeZone::UTC),
            vavailability: None,
            limits,
        })
    }

    /// Sets the base `VCALENDAR` object into which the generated `VFREEBUSY` will be inserted.
    pub fn set_base_object(&mut self, vcalendar: Document) {
        self.base_object = Some(vcalendar);
    }

    /// Sets a `VAVAILABILITY` calendar document.
    pub fn set_vavailability(&mut self, vcalendar: Document) {
        self.vavailability = Some(vcalendar);
    }

    /// Replaces the input calendar documents.
    pub fn set_objects(&mut self, objects: Vec<Document>) {
        self.objects = objects;
    }

    /// Sets the reference timezone for floating times and all-day events.
    pub fn set_time_zone(&mut self, tz: TimeZone) {
        self.time_zone = tz;
    }

    /// Sets custom resource [`Limits`] on this generator.
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Computes the free-busy report and returns the resulting `VCALENDAR` document.
    pub fn get_result(&self) -> Result<Document, VObjectError> {
        let mut fb_data = FreeBusyData::new(
            self.start.timestamp().as_second(),
            self.end.timestamp().as_second(),
        );
        let max_intervals = self
            .limits
            .max_properties
            .min(self.limits.max_recurrences.saturating_mul(4))
            .max(64);
        let mut interval_ops = 0usize;
        if let Some(ref vavail) = self.vavailability {
            self.calculate_availability(&mut fb_data, vavail, &mut interval_ops, max_intervals)?;
        }
        self.calculate_busy(&mut fb_data, &mut interval_ops, max_intervals)?;
        self.generate_calendar(&fb_data)
    }

    fn record_interval(
        fb_data: &mut FreeBusyData,
        start: i64,
        end: i64,
        fb_type: &str,
        interval_ops: &mut usize,
        max_intervals: usize,
    ) -> Result<(), VObjectError> {
        *interval_ops += 1;
        if *interval_ops > max_intervals {
            return Err(VObjectError::LimitExceeded {
                limit: "max_properties",
                detail: format!("free-busy generation exceeded {max_intervals} interval operations"),
            });
        }
        fb_data.add_bounded(start, end, fb_type, max_intervals)
    }

    fn calculate_availability(
        &self,
        fb_data: &mut FreeBusyData,
        vavail_doc: &Document,
        interval_ops: &mut usize,
        max_intervals: usize,
    ) -> Result<(), VObjectError> {
        let mut comps: Vec<&Component> = vavail_doc.root.select_components("VAVAILABILITY");
        comps.sort_by_key(|c| {
            let p = c
                .first_property("PRIORITY")
                .and_then(|pr| pr.value_string().parse::<i64>().ok())
                .unwrap_or(0);
            if p == 0 { 10 } else { p }
        });

        struct KeptAvailability<'a> {
            comp: &'a Component,
            raw_s_ts: Option<i64>,
            raw_e_ts: Option<i64>,
            start: ZonedDateTime,
            end: ZonedDateTime,
        }

        let mut kept: Vec<KeptAvailability<'_>> = Vec::new();
        let mut comparisons = 0usize;
        for vavail in comps {
            let (raw_s, raw_e) = vavail.effective_start_end(Some(&vavail_doc.root))?;
            let raw_s_ts = raw_s.as_ref().map(|s| s.timestamp().as_second());
            let raw_e_ts = raw_e.as_ref().map(|e| e.timestamp().as_second());
            let comp_start = match raw_s {
                Some(ref s) if s.timestamp() >= self.start.timestamp() => s.clone(),
                _ => self.start.clone(),
            };
            let comp_end = match raw_e {
                Some(ref e) if e.timestamp() <= self.end.timestamp() => e.clone(),
                _ => self.end.clone(),
            };
            if comp_start.timestamp() > self.end.timestamp() || comp_end.timestamp() < self.start.timestamp()
            {
                continue;
            }
            let cs_ts = comp_start.timestamp().as_second();
            let ce_ts = comp_end.timestamp().as_second();
            let mut covered = false;
            for higher in &kept {
                comparisons += 1;
                if comparisons > self.limits.max_rrule_steps {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_rrule_steps",
                        detail: format!(
                            "VAVAILABILITY selection exceeded {} comparisons",
                            self.limits.max_rrule_steps
                        ),
                    });
                }
                let s_ok = higher.raw_s_ts.is_none_or(|s| s < cs_ts);
                let e_ok = higher.raw_e_ts.is_none_or(|e| e > ce_ts);
                if s_ok && e_ok {
                    covered = true;
                    break;
                }
            }
            if !covered {
                kept.push(KeptAvailability {
                    comp: vavail,
                    raw_s_ts,
                    raw_e_ts,
                    start: comp_start,
                    end: comp_end,
                });
            }
        }

        for entry in kept.into_iter().rev() {
            let vavail = entry.comp;
            let vavail_start = entry.start;
            let vavail_end = entry.end;
            let busy_type = vavail
                .first_property("BUSYTYPE")
                .map(|p| p.value_string().to_ascii_uppercase())
                .unwrap_or_else(|| "BUSY-UNAVAILABLE".to_owned());

            Self::record_interval(
                fb_data,
                vavail_start.timestamp().as_second(),
                vavail_end.timestamp().as_second(),
                &busy_type,
                interval_ops,
                max_intervals,
            )?;

            for available in vavail.select_components("AVAILABLE") {
                let (Some(avail_start), Some(avail_end)) =
                    available.effective_start_end(Some(&vavail_doc.root))?
                else {
                    continue;
                };
                Self::record_interval(
                    fb_data,
                    avail_start.timestamp().as_second(),
                    avail_end.timestamp().as_second(),
                    "FREE",
                    interval_ops,
                    max_intervals,
                )?;

                if let Some(rrule_prop) = available.first_property("RRULE") {
                    let mut rr = RRuleIterator::from_str(
                        &rrule_prop.value_string(),
                        avail_start.clone(),
                        self.limits,
                    )?;
                    rr.fast_forward(&vavail_start)?;
                    let diff_secs = avail_end.timestamp().as_second() - avail_start.timestamp().as_second();
                    let mut count = 0usize;
                    while rr.valid() {
                        count += 1;
                        if count > self.limits.max_recurrences {
                            return Err(VObjectError::MaxInstancesExceeded(self.limits.max_recurrences));
                        }
                        let Some(recur_start) = rr.current() else {
                            break;
                        };
                        if recur_start.timestamp() > vavail_end.timestamp() {
                            break;
                        }
                        let mut recur_end = recur_start
                            .checked_add(SignedDuration::from_secs(diff_secs))
                            .map_err(|e| VObjectError::InvalidData(e.to_string()))?;
                        if recur_end.timestamp() > vavail_end.timestamp() {
                            recur_end = vavail_end.clone();
                        }
                        Self::record_interval(
                            fb_data,
                            recur_start.timestamp().as_second(),
                            recur_end.timestamp().as_second(),
                            "FREE",
                            interval_ops,
                            max_intervals,
                        )?;
                        rr.advance()?;
                    }
                }
            }
        }
        Ok(())
    }

    fn calculate_busy(
        &self,
        fb_data: &mut FreeBusyData,
        interval_ops: &mut usize,
        max_intervals: usize,
    ) -> Result<(), VObjectError> {
        for doc in &self.objects {
            for comp in doc.get_base_components(None) {
                match comp.name.as_str() {
                    "VEVENT" => {
                        let mut fb_type = "BUSY";
                        if comp
                            .first_property("TRANSP")
                            .is_some_and(|p| p.value_string().eq_ignore_ascii_case("TRANSPARENT"))
                        {
                            continue;
                        }
                        if let Some(status_prop) = comp.first_property("STATUS") {
                            let st = status_prop.value_string().to_ascii_uppercase();
                            if st == "CANCELLED" {
                                continue;
                            }
                            if st == "TENTATIVE" {
                                fb_type = "BUSY-TENTATIVE";
                            }
                        }

                        let mut times: Vec<(ZonedDateTime, ZonedDateTime)> = Vec::new();
                        if comp.first_property("RRULE").is_some() {
                            let uid = comp
                                .first_property("UID")
                                .map(Property::value_string)
                                .unwrap_or_default();
                            let mut it = match EventIterator::from_calendar(
                                doc,
                                &uid,
                                Some(&self.time_zone),
                                self.limits,
                            ) {
                                Ok(it) => it,
                                Err(VObjectError::NoInstances(_)) => continue,
                                Err(e) => return Err(e),
                            };
                            it.fast_forward(&self.start, Some(&doc.root))?;
                            let mut remaining = self.limits.max_recurrences;
                            while it.valid()? && remaining > 0 {
                                remaining -= 1;
                                let Some(s) = it.dt_start() else {
                                    break;
                                };
                                if s.timestamp() > self.end.timestamp() {
                                    break;
                                }
                                if let Some(e) = it.dt_end(Some(&doc.root))? {
                                    times.push((s, e));
                                }
                                it.advance(Some(&doc.root))?;
                            }
                        } else if let Some(dtstart_prop) = comp.first_property("DTSTART") {
                            let Some(start_time) =
                                dtstart_prop.get_datetime(Some(&self.time_zone), Some(&doc.root))?
                            else {
                                continue;
                            };
                            if start_time.timestamp() > self.end.timestamp() {
                                continue;
                            }
                            let end_time = if let Some(dtend) = comp.first_property("DTEND") {
                                dtend.get_datetime(Some(&self.time_zone), Some(&doc.root))?
                            } else if let Some(dur) = comp.first_property("DURATION") {
                                Some(dur.get_duration()?.add_to_zoned(&start_time)?)
                            } else if !dtstart_prop.has_time() {
                                Some(
                                    start_time
                                        .checked_add(jiff::Span::new().days(1))
                                        .map_err(|e| VObjectError::InvalidData(e.to_string()))?,
                                )
                            } else {
                                None
                            };
                            if let Some(et) = end_time {
                                times.push((start_time, et));
                            }
                        }

                        for (s, e) in times {
                            if s.timestamp() > self.end.timestamp() {
                                break;
                            }
                            if e.timestamp() < self.start.timestamp() {
                                break;
                            }
                            Self::record_interval(
                                fb_data,
                                s.timestamp().as_second(),
                                e.timestamp().as_second(),
                                fb_type,
                                interval_ops,
                                max_intervals,
                            )?;
                        }
                    }
                    "VFREEBUSY" => {
                        for fb_prop in comp.select_properties("FREEBUSY") {
                            let fb_type = fb_prop
                                .param_value("FBTYPE")
                                .map(|s| s.to_ascii_uppercase())
                                .unwrap_or_else(|| "BUSY".to_owned());
                            if fb_type == "FREE" {
                                continue;
                            }
                            for period in fb_prop.parts() {
                                let Some((s_str, e_str)) = period.split_once('/') else {
                                    continue;
                                };
                                let s = DateTimeParser::parse_datetime(s_str, None)?;
                                let e = if e_str.starts_with('P') || e_str.starts_with("-P") {
                                    DateTimeParser::parse_duration(e_str)?.add_to_zoned(&s)?
                                } else {
                                    DateTimeParser::parse_datetime(e_str, None)?
                                };
                                if self.start.timestamp() > e.timestamp()
                                    || self.end.timestamp() < s.timestamp()
                                {
                                    continue;
                                }
                                Self::record_interval(
                                    fb_data,
                                    s.timestamp().as_second(),
                                    e.timestamp().as_second(),
                                    &fb_type,
                                    interval_ops,
                                    max_intervals,
                                )?;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn generate_calendar(&self, fb_data: &FreeBusyData) -> Result<Document, VObjectError> {
        let mut cal = match &self.base_object {
            Some(base) => base.clone(),
            None => Document::new_vcalendar(),
        };

        let mut vfb = Component::new("VFREEBUSY");
        let mut dtstart = Property::new("DTSTART", "", ValueType::DateTime);
        dtstart.set_datetimes(std::slice::from_ref(&self.start), false);
        vfb.add_property(dtstart);

        let mut dtend = Property::new("DTEND", "", ValueType::DateTime);
        dtend.set_datetimes(std::slice::from_ref(&self.end), false);
        vfb.add_property(dtend);

        vfb.add_property(Property::new("DTSTAMP", now_utc_ical(), ValueType::DateTime));

        for slot in fb_data.data() {
            let bt = slot.fb_type.to_ascii_uppercase();
            if bt == "FREE" {
                continue;
            }
            let s_ts = Timestamp::from_second(slot.start)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?
                .to_zoned_datetime(TimeZone::UTC);
            let e_ts = Timestamp::from_second(slot.end)
                .map_err(|e| VObjectError::InvalidData(e.to_string()))?
                .to_zoned_datetime(TimeZone::UTC);
            let period_str = format!(
                "{:04}{:02}{:02}T{:02}{:02}{:02}Z/{:04}{:02}{:02}T{:02}{:02}{:02}Z",
                s_ts.year(),
                s_ts.month(),
                s_ts.day(),
                s_ts.hour(),
                s_ts.minute(),
                s_ts.second(),
                e_ts.year(),
                e_ts.month(),
                e_ts.day(),
                e_ts.hour(),
                e_ts.minute(),
                e_ts.second()
            );
            let mut prop = Property::new("FREEBUSY", period_str, ValueType::Period);
            if bt != "BUSY" {
                prop.set_param("FBTYPE", bt);
            }
            vfb.add_property(prop);
        }

        cal.root.add_component(vfb);
        Ok(cal)
    }
}
