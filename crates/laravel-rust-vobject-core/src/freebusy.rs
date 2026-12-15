//! Free-busy timeline data and generator matching `Sabre\VObject\FreeBusyData` and
//! `Sabre\VObject\FreeBusyGenerator`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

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

/// Manages merged/split free-busy intervals over `[start, end]`.
///
/// Mirrors PHP's `Sabre\VObject\FreeBusyData`.
#[derive(Debug, Clone)]
pub struct FreeBusyData {
    start: i64,
    end: i64,
    data: Vec<FreeBusySlot>,
}

impl FreeBusyData {
    /// Creates a new timeline initialized to `"FREE"` across `[start, end]`.
    #[must_use]
    pub fn new(start: i64, end: i64) -> Self {
        Self {
            start,
            end,
            data: vec![FreeBusySlot {
                start,
                end,
                fb_type: "FREE".to_owned(),
            }],
        }
    }

    /// Inserts a busy/free interval `[start, end]` of `fb_type`, splitting or merging adjacent
    /// slots identically to PHP `FreeBusyData::add()`.
    pub fn add(&mut self, mut start: i64, mut end: i64, fb_type: &str) {
        if start > self.end || end < self.start || self.data.is_empty() {
            return;
        }
        if start < self.start {
            start = self.start;
        }
        if end > self.end {
            end = self.end;
        }

        let mut current_index = 0usize;
        while current_index + 1 < self.data.len() && start > self.data[current_index].end {
            current_index += 1;
        }

        let mut insert_start_index = current_index + 1;
        let new_item = FreeBusySlot {
            start,
            end,
            fb_type: fb_type.to_owned(),
        };

        let preceding = self.data[insert_start_index - 1].clone();
        if preceding.start == start {
            insert_start_index -= 1;
        }

        current_index = insert_start_index.saturating_sub(1);
        while current_index + 1 < self.data.len() && end > self.data[current_index].end {
            current_index += 1;
        }

        let mut new_items = vec![new_item.clone()];
        let mut items_to_delete = current_index as isize - insert_start_index as isize;
        if self.data[current_index].end <= end {
            items_to_delete += 1;
        }

        if items_to_delete == -1 {
            items_to_delete = 0;
            if new_item.end < preceding.end {
                new_items.push(FreeBusySlot {
                    start: new_item.end + 1,
                    end: preceding.end,
                    fb_type: preceding.fb_type,
                });
            }
        }

        let del_count =
            (items_to_delete.max(0) as usize).min(self.data.len().saturating_sub(insert_start_index));
        self.data
            .splice(insert_start_index..insert_start_index + del_count, new_items);

        let mut do_merge = false;
        let mut merge_offset = insert_start_index;
        let mut merge_item = new_item;
        let mut merge_delete = 1usize;

        if insert_start_index > 0 {
            self.data[insert_start_index - 1].end = start;
            if self.data[insert_start_index - 1].fb_type == self.data[insert_start_index].fb_type {
                do_merge = true;
                merge_offset -= 1;
                merge_delete += 1;
                merge_item.start = self.data[insert_start_index - 1].start;
            }
        }
        if insert_start_index + 1 < self.data.len() {
            self.data[insert_start_index + 1].start = end;
            if self.data[insert_start_index + 1].fb_type == self.data[insert_start_index].fb_type {
                do_merge = true;
                merge_delete += 1;
                merge_item.end = self.data[insert_start_index + 1].end;
            }
        }
        if do_merge {
            let end_idx = (merge_offset + merge_delete).min(self.data.len());
            self.data.splice(merge_offset..end_idx, [merge_item]);
        }
    }

    /// Returns the timeline slots.
    #[must_use]
    pub fn data(&self) -> &[FreeBusySlot] {
        &self.data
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

    /// Computes the free-busy report and returns the resulting `VCALENDAR` document.
    pub fn get_result(&self) -> Result<Document, VObjectError> {
        let mut fb_data = FreeBusyData::new(
            self.start.timestamp().as_second(),
            self.end.timestamp().as_second(),
        );
        if let Some(ref vavail) = self.vavailability {
            self.calculate_availability(&mut fb_data, vavail)?;
        }
        self.calculate_busy(&mut fb_data)?;
        self.generate_calendar(&fb_data)
    }

    fn calculate_availability(
        &self,
        fb_data: &mut FreeBusyData,
        vavail_doc: &Document,
    ) -> Result<(), VObjectError> {
        let mut comps: Vec<&Component> = vavail_doc.root.select_components("VAVAILABILITY");
        comps.sort_by_key(|c| {
            let p = c
                .first_property("PRIORITY")
                .and_then(|pr| pr.value_string().parse::<i64>().ok())
                .unwrap_or(0);
            if p == 0 { 10 } else { p }
        });

        let mut kept: Vec<&Component> = Vec::new();
        for vavail in comps {
            let (raw_s, raw_e) = vavail.effective_start_end(Some(&vavail_doc.root))?;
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
            let mut covered = false;
            for higher in &kept {
                let (hs, he) = higher.effective_start_end(Some(&vavail_doc.root))?;
                let s_ok = hs.is_none_or(|s| s.timestamp() < comp_start.timestamp());
                let e_ok = he.is_none_or(|e| e.timestamp() > comp_end.timestamp());
                if s_ok && e_ok {
                    covered = true;
                    break;
                }
            }
            if !covered {
                kept.push(vavail);
            }
        }

        for vavail in kept.into_iter().rev() {
            let busy_type = vavail
                .first_property("BUSYTYPE")
                .map(|p| p.value_string().to_ascii_uppercase())
                .unwrap_or_else(|| "BUSY-UNAVAILABLE".to_owned());
            let (raw_s, raw_e) = vavail.effective_start_end(Some(&vavail_doc.root))?;
            let vavail_start = match raw_s {
                Some(ref s) if s.timestamp() >= self.start.timestamp() => s.clone(),
                _ => self.start.clone(),
            };
            let vavail_end = match raw_e {
                Some(ref e) if e.timestamp() <= self.end.timestamp() => e.clone(),
                _ => self.end.clone(),
            };

            fb_data.add(
                vavail_start.timestamp().as_second(),
                vavail_end.timestamp().as_second(),
                &busy_type,
            );

            for available in vavail.select_components("AVAILABLE") {
                let (Some(avail_start), Some(avail_end)) =
                    available.effective_start_end(Some(&vavail_doc.root))?
                else {
                    continue;
                };
                fb_data.add(
                    avail_start.timestamp().as_second(),
                    avail_end.timestamp().as_second(),
                    "FREE",
                );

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
                        fb_data.add(
                            recur_start.timestamp().as_second(),
                            recur_end.timestamp().as_second(),
                            "FREE",
                        );
                        rr.advance()?;
                    }
                }
            }
        }
        Ok(())
    }

    fn calculate_busy(&self, fb_data: &mut FreeBusyData) -> Result<(), VObjectError> {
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
                            fb_data.add(s.timestamp().as_second(), e.timestamp().as_second(), fb_type);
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
                                fb_data.add(s.timestamp().as_second(), e.timestamp().as_second(), &fb_type);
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
