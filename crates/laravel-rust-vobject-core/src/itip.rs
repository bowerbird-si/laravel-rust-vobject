//! iTIP (RFC 5546) scheduling broker and message types matching `Sabre\VObject\ITip\Broker` and
//! `Sabre\VObject\ITip\Message`.
//!
//! Provenance: translated from `sabre/vobject` 5.0.0 (`BSD-3-Clause`).

use std::collections::{BTreeMap, HashMap};

use jiff::tz::TimeZone;

use crate::datetime::{DateTimeParser, ParsedDateOrDuration};
use crate::error::VObjectError;
use crate::limits::Limits;
use crate::model::{Child, Component, Document, Property, ValueType};
use crate::recur::EventIterator;
use crate::util::{count_component_properties, estimate_component_bytes, now_utc_ical};

/// An iTIP scheduling message matching `Sabre\VObject\ITip\Message`.
#[derive(Debug, Clone)]
pub struct ITipMessage {
    /// Event `UID`.
    pub uid: String,
    /// Component name (e.g. `"VEVENT"`).
    pub component: String,
    /// iTIP method (`"REQUEST"`, `"REPLY"`, `"CANCEL"`).
    pub method: Option<String>,
    /// Event `SEQUENCE` number.
    pub sequence: Option<i64>,
    /// Normalized sender address (`mailto:...`).
    pub sender: String,
    /// Optional sender `CN` display name.
    pub sender_name: Option<String>,
    /// Normalized recipient address (`mailto:...`).
    pub recipient: String,
    /// Optional recipient `CN` display name.
    pub recipient_name: Option<String>,
    /// Optional RFC 6638 schedule status (`"1.2;Delivered"`).
    pub schedule_status: Option<String>,
    /// The iCalendar payload document.
    pub message: Document,
    /// Whether the change is considered significant per RFC 5546 §2.1.4.
    pub significant_change: bool,
}

impl ITipMessage {
    /// Returns the numeric code prefix of `schedule_status` (e.g. `"1.2"` from `"1.2;Delivered"`).
    ///
    /// Mirrors PHP's `ITip\Message::getScheduleStatus()`.
    #[must_use]
    pub fn schedule_status_code(&self) -> Option<&str> {
        let status = self.schedule_status.as_deref()?;
        if status.is_empty() {
            return None;
        }
        Some(status.split(';').next().unwrap_or(status))
    }
}

/// Processes incoming iTIP messages and generates outgoing scheduling messages from event diffs.
///
/// Mirrors PHP's `Sabre\VObject\ITip\Broker`.
#[derive(Debug, Clone)]
pub struct Broker {
    /// Whether to ignore attendees/organizers with `SCHEDULE-AGENT=CLIENT` (RFC 6638).
    pub schedule_agent_server_rules: bool,
    /// Properties whose modification triggers `significant_change = true`.
    pub significant_change_properties: Vec<String>,
    /// Resource bounds for recurrence lookup during reply processing.
    pub limits: Limits,
}

impl Default for Broker {
    fn default() -> Self {
        Self {
            schedule_agent_server_rules: true,
            significant_change_properties: vec![
                "DTSTART".to_owned(),
                "DTEND".to_owned(),
                "DURATION".to_owned(),
                "DUE".to_owned(),
                "RRULE".to_owned(),
                "RDATE".to_owned(),
                "EXDATE".to_owned(),
                "STATUS".to_owned(),
            ],
            limits: Limits::default(),
        }
    }
}

#[derive(Debug, Clone)]
struct AttendeeInstance {
    id: String,
    partstat: String,
}

#[derive(Debug, Clone)]
struct AttendeeInfo {
    href: String,
    name: Option<String>,
    force_send: Option<String>,
    instances: Vec<AttendeeInstance>,
}

#[derive(Debug, Clone, Default)]
struct EventInfo {
    uid: String,
    organizer: Option<String>,
    organizer_name: Option<String>,
    organizer_schedule_agent: String,
    organizer_force_send: Option<String>,
    instances: BTreeMap<String, Component>,
    attendees_order: Vec<String>,
    attendees: HashMap<String, AttendeeInfo>,
    sequence: Option<i64>,
    exdate: Vec<String>,
    timezone: Option<TimeZone>,
    significant_change_key: String,
    status: Option<String>,
}

impl Broker {
    /// Creates a new `Broker` with default RFC 5546 / RFC 6638 settings.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets custom resource [`Limits`] on this broker.
    #[must_use]
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Processes an incoming iTIP message (`REQUEST`, `CANCEL`, or `REPLY`) against an optional
    /// existing `VCALENDAR`, returning the updated `VCALENDAR` (or `Ok(None)` if ignored).
    ///
    /// Mirrors PHP's `ITip\Broker::processMessage($itipMessage, $existingObject)`.
    pub fn process_message(
        &self,
        itip_message: &ITipMessage,
        existing: Option<Document>,
    ) -> Result<Option<Document>, VObjectError> {
        if itip_message.component != "VEVENT" {
            return Ok(None);
        }
        match itip_message.method.as_deref() {
            Some("REQUEST") => Ok(Some(self.process_request(itip_message, existing))),
            Some("CANCEL") => Ok(self.process_cancel(itip_message, existing)),
            Some("REPLY") => self.process_reply(itip_message, existing),
            _ => Ok(None),
        }
    }

    /// Inspects a new/updated/deleted `VCALENDAR` from the perspective of `user_hrefs` and returns
    /// any outgoing [`ITipMessage`]s to deliver.
    ///
    /// Mirrors PHP's `ITip\Broker::parseEvent($calendar, $userHref, $oldCalendar)`.
    pub fn parse_event(
        &self,
        calendar: Option<&Document>,
        user_hrefs: &[&str],
        old_calendar: Option<&Document>,
    ) -> Result<Vec<ITipMessage>, VObjectError> {
        let old_info = if let Some(old_cal) = old_calendar {
            if old_cal.root.first_component("VEVENT").is_none() {
                return Ok(Vec::new());
            }
            self.parse_event_info(old_cal)?
        } else {
            EventInfo {
                organizer_schedule_agent: "SERVER".to_owned(),
                ..EventInfo::default()
            }
        };

        let (base_calendar, event_info) = if let Some(cal) = calendar {
            if cal.root.first_component("VEVENT").is_none() {
                return Ok(Vec::new());
            }
            let mut info = self.parse_event_info(cal)?;
            if info.attendees.is_empty() && old_info.attendees.is_empty() {
                return Ok(Vec::new());
            }
            if info.organizer.is_none() && old_info.organizer.is_none() {
                return Ok(Vec::new());
            }
            if info.organizer.is_none() && old_info.organizer.is_some() {
                info.organizer = old_info.organizer.clone();
                info.organizer_name = old_info.organizer_name.clone();
            }
            (cal, info)
        } else {
            let Some(old_cal) = old_calendar else {
                return Ok(Vec::new());
            };
            let mut info = old_info.clone();
            if info.organizer.as_deref().is_some_and(|o| user_hrefs.contains(&o)) {
                info.attendees.clear();
                info.attendees_order.clear();
                info.sequence = Some(info.sequence.unwrap_or(0) + 1);
            } else {
                for att in info.attendees.values_mut() {
                    if user_hrefs.contains(&att.href.as_str()) {
                        att.instances = vec![AttendeeInstance {
                            id: "master".to_owned(),
                            partstat: "DECLINED".to_owned(),
                        }];
                    }
                }
            }
            (old_cal, info)
        };

        if event_info
            .organizer
            .as_deref()
            .is_some_and(|o| user_hrefs.contains(&o))
        {
            return self.parse_event_for_organizer(base_calendar, &event_info, &old_info);
        }

        for href in &event_info.attendees_order {
            if let Some(att) = event_info.attendees.get(href)
                && user_hrefs.contains(&att.href.as_str())
            {
                if old_calendar.is_some() {
                    return self.parse_event_for_attendee(base_calendar, &event_info, &old_info, &att.href);
                }
                if att.instances.iter().any(|i| i.partstat != "NEEDS-ACTION") {
                    return self.parse_event_for_attendee(base_calendar, &event_info, &old_info, &att.href);
                }
                break;
            }
        }

        Ok(Vec::new())
    }

    fn process_request(&self, itip_message: &ITipMessage, existing: Option<Document>) -> Document {
        let mut cal = match existing {
            Some(mut c) => {
                c.root.children.retain(|ch| !matches!(ch, Child::Component(_)));
                c
            }
            None => Document::new_vcalendar(),
        };
        for comp in itip_message.message.root.components() {
            cal.root.add_component(comp.clone());
        }
        cal
    }

    fn process_cancel(&self, itip_message: &ITipMessage, existing: Option<Document>) -> Option<Document> {
        let mut cal = existing?;
        for ch in &mut cal.root.children {
            if let Child::Component(ev) = ch
                && ev.name == "VEVENT"
            {
                ev.set_property(Property::new("STATUS", "CANCELLED", ValueType::FlatText));
                if let Some(seq) = itip_message.sequence {
                    ev.set_property(Property::new("SEQUENCE", seq.to_string(), ValueType::Integer));
                }
            }
        }
        Some(cal)
    }

    fn process_reply(
        &self,
        itip_message: &ITipMessage,
        existing: Option<Document>,
    ) -> Result<Option<Document>, VObjectError> {
        let Some(mut cal) = existing else {
            return Ok(None);
        };
        let mut instances: BTreeMap<String, String> = BTreeMap::new();
        let mut request_status = "2.0".to_owned();

        for ev in itip_message.message.root.select_components("VEVENT") {
            let recur_id = if let Some(rid) = ev.first_property("RECURRENCE-ID") {
                rid.get_datetime(None, Some(&itip_message.message.root))?
                    .map(|z| z.timestamp().as_second().to_string())
                    .unwrap_or_else(|| "master".to_owned())
            } else {
                "master".to_owned()
            };
            if let Some(att) = ev.first_property("ATTENDEE")
                && let Some(ps) = att.param_value("PARTSTAT")
            {
                instances.insert(recur_id, ps);
            }
            if let Some(rs) = ev.first_property("REQUEST-STATUS") {
                let raw = rs.value_string();
                request_status = raw.split(';').next().unwrap_or("2.0").to_owned();
            }
        }

        let mut has_master = false;
        let cal_root_snapshot = cal.root.clone();
        for ch in &mut cal.root.children {
            let Child::Component(ev) = ch else {
                continue;
            };
            if ev.name != "VEVENT" {
                continue;
            }
            let recur_id = if let Some(rid) = ev.first_property("RECURRENCE-ID") {
                rid.get_datetime(None, Some(&cal_root_snapshot))?
                    .map(|z| z.timestamp().as_second().to_string())
                    .unwrap_or_else(|| "master".to_owned())
            } else {
                has_master = true;
                "master".to_owned()
            };

            if let Some(partstat) = instances.remove(&recur_id) {
                let mut found = false;
                for p_ch in &mut ev.children {
                    if let Child::Property(p) = p_ch
                        && p.name == "ATTENDEE"
                        && p.value_string() == itip_message.sender
                    {
                        found = true;
                        p.set_param("PARTSTAT", partstat.clone());
                        p.set_param("SCHEDULE-STATUS", request_status.clone());
                        p.remove_param("RSVP");
                        break;
                    }
                }
                if !found {
                    let mut att =
                        Property::new("ATTENDEE", itip_message.sender.clone(), ValueType::CalAddress);
                    att.set_param("PARTSTAT", partstat);
                    if let Some(ref cn) = itip_message.sender_name {
                        att.set_param("CN", cn.clone());
                    }
                    ev.add_property(att);
                }
            }
        }

        if !has_master {
            return Ok(None);
        }

        // Remaining instances are replies to generated occurrences not yet present as overrides.
        for (recur_id_str, partstat) in instances {
            let Ok(target_ts) = recur_id_str.parse::<i64>() else {
                continue;
            };
            let mut it = EventIterator::from_calendar(&cal, &itip_message.uid, None, self.limits)?;
            let mut matched: Option<Component> = None;
            let mut iters = 1000usize;
            while it.valid()? && iters > 0 {
                let obj = it.event_object(Some(&cal.root))?;
                it.advance(Some(&cal.root))?;
                if let Some(rid) = obj.first_property("RECURRENCE-ID")
                    && let Some(dt) = rid.get_datetime(None, Some(&cal.root))?
                    && dt.timestamp().as_second() == target_ts
                {
                    matched = Some(obj);
                    break;
                }
                iters -= 1;
            }
            if let Some(mut new_obj) = matched {
                new_obj.remove("RRULE");
                new_obj.remove("EXDATE");
                new_obj.remove("RDATE");
                let mut found = false;
                for p_ch in &mut new_obj.children {
                    if let Child::Property(p) = p_ch
                        && p.name == "ATTENDEE"
                        && p.value_string() == itip_message.sender
                    {
                        found = true;
                        p.set_param("PARTSTAT", partstat.clone());
                        break;
                    }
                }
                if !found {
                    let mut att =
                        Property::new("ATTENDEE", itip_message.sender.clone(), ValueType::CalAddress);
                    att.set_param("PARTSTAT", partstat);
                    if let Some(ref cn) = itip_message.sender_name {
                        att.set_param("CN", cn.clone());
                    }
                    new_obj.add_property(att);
                }
                cal.root.add_component(new_obj);
            }
        }

        Ok(Some(cal))
    }

    fn parse_event_for_organizer(
        &self,
        calendar: &Document,
        event_info: &EventInfo,
        old_info: &EventInfo,
    ) -> Result<Vec<ITipMessage>, VObjectError> {
        let mut order: Vec<String> = Vec::new();
        type MergedAttendee = (
            Vec<AttendeeInstance>,
            Vec<AttendeeInstance>,
            Option<String>,
            Option<String>,
        );
        let mut merged: HashMap<String, MergedAttendee> = HashMap::new();

        for href in &old_info.attendees_order {
            if let Some(a) = old_info.attendees.get(href) {
                order.push(href.clone());
                merged.insert(
                    href.clone(),
                    (a.instances.clone(), Vec::new(), a.name.clone(), None),
                );
            }
        }
        for href in &event_info.attendees_order {
            if let Some(a) = event_info.attendees.get(href) {
                if let Some(entry) = merged.get_mut(href) {
                    entry.1 = a.instances.clone();
                    entry.2 = a.name.clone();
                    entry.3 = a.force_send.clone();
                } else {
                    order.push(href.clone());
                    merged.insert(
                        href.clone(),
                        (
                            Vec::new(),
                            a.instances.clone(),
                            a.name.clone(),
                            a.force_send.clone(),
                        ),
                    );
                }
            }
        }

        let organizer = event_info.organizer.clone().unwrap_or_default();
        let mut messages = Vec::new();
        let vtzs = calendar.root.select_components("VTIMEZONE");
        let vtz_props: usize = vtzs.iter().map(|c| count_component_properties(c)).sum();
        let vtz_bytes: usize = vtzs.iter().map(|c| estimate_component_bytes(c)).sum();
        let mut total_props = 0usize;
        let mut total_bytes = 0usize;

        for href in order {
            if href == organizer {
                continue;
            }
            let Some((old_insts, new_insts, name, force_send)) = merged.remove(&href) else {
                continue;
            };
            if messages.len() >= self.limits.max_components {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_components",
                    detail: format!("iTIP message count exceeded {}", self.limits.max_components),
                });
            }
            total_props = total_props.saturating_add(vtz_props.saturating_add(4));
            total_bytes = total_bytes.saturating_add(vtz_bytes.saturating_add(256));
            if total_props > self.limits.max_properties {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_properties",
                    detail: format!("iTIP output properties exceeded {}", self.limits.max_properties),
                });
            }
            if total_bytes > self.limits.max_input_bytes {
                return Err(VObjectError::LimitExceeded {
                    limit: "max_input_bytes",
                    detail: format!("iTIP output size exceeded {} bytes", self.limits.max_input_bytes),
                });
            }
            let mut ical_msg = Document::new_vcalendar();
            for vtz in &vtzs {
                ical_msg.root.add_component((*vtz).clone());
            }

            let is_cancel = new_insts.is_empty() || event_info.status.as_deref() == Some("CANCELLED");

            let (method, significant) = if is_cancel {
                let mut cancel_bytes = event_info
                    .uid
                    .len()
                    .saturating_add(organizer.len())
                    .saturating_add(href.len())
                    .saturating_add(event_info.organizer_name.as_deref().map_or(0, str::len))
                    .saturating_add(name.as_deref().map_or(0, str::len))
                    .saturating_add(128);
                let mut cancel_props = 5usize;
                if let Some(first_ev) = calendar.root.first_component("VEVENT") {
                    for pname in ["SUMMARY", "DTSTART", "DTEND", "DURATION"] {
                        if let Some(p) = first_ev.first_property(pname) {
                            cancel_props += 1;
                            cancel_bytes =
                                cancel_bytes.saturating_add(crate::util::estimate_property_bytes(p));
                        }
                    }
                }
                total_props = total_props.saturating_add(cancel_props);
                total_bytes = total_bytes.saturating_add(cancel_bytes);
                if total_props > self.limits.max_properties {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_properties",
                        detail: format!("iTIP output properties exceeded {}", self.limits.max_properties),
                    });
                }
                if total_bytes > self.limits.max_input_bytes {
                    return Err(VObjectError::LimitExceeded {
                        limit: "max_input_bytes",
                        detail: format!("iTIP output size exceeded {} bytes", self.limits.max_input_bytes),
                    });
                }
                ical_msg
                    .root
                    .set_property(Property::new("METHOD", "CANCEL", ValueType::FlatText));
                let mut ev = Component::new("VEVENT");
                ev.add_property(Property::new("UID", event_info.uid.clone(), ValueType::FlatText));
                ev.add_property(Property::new("DTSTAMP", now_utc_ical(), ValueType::DateTime));
                if let Some(seq) = event_info.sequence {
                    ev.add_property(Property::new("SEQUENCE", seq.to_string(), ValueType::Integer));
                }
                if let Some(first_ev) = calendar.root.first_component("VEVENT") {
                    if let Some(sum) = first_ev.first_property("SUMMARY") {
                        ev.add_property(Property::new("SUMMARY", sum.value_string(), ValueType::FlatText));
                    }
                    if let Some(ds) = first_ev.first_property("DTSTART") {
                        ev.add_property(ds.clone());
                    }
                    if let Some(de) = first_ev.first_property("DTEND") {
                        ev.add_property(de.clone());
                    } else if let Some(dur) = first_ev.first_property("DURATION") {
                        ev.add_property(dur.clone());
                    }
                }
                let mut org = Property::new("ORGANIZER", organizer.clone(), ValueType::CalAddress);
                if let Some(ref cn) = event_info.organizer_name {
                    org.set_param("CN", cn.clone());
                }
                ev.add_property(org);

                let mut att = Property::new("ATTENDEE", href.clone(), ValueType::CalAddress);
                if let Some(ref cn) = name {
                    att.set_param("CN", cn.clone());
                }
                ev.add_property(att);
                ical_msg.root.add_component(ev);
                ("CANCEL".to_owned(), true)
            } else {
                ical_msg
                    .root
                    .set_property(Property::new("METHOD", "REQUEST", ValueType::FlatText));
                let old_ids: Vec<&str> = old_insts.iter().map(|i| i.id.as_str()).collect();
                let new_ids: Vec<&str> = new_insts.iter().map(|i| i.id.as_str()).collect();
                let sig = force_send.as_deref() == Some("REQUEST")
                    || old_ids.len() != new_ids.len()
                    || old_ids.iter().any(|id| !new_ids.contains(id))
                    || old_info.significant_change_key != event_info.significant_change_key;

                for inst in &new_insts {
                    let Some(src_ev) = event_info.instances.get(&inst.id) else {
                        continue;
                    };
                    let ev_props = count_component_properties(src_ev);
                    let ev_bytes = estimate_component_bytes(src_ev);
                    total_props = total_props.saturating_add(ev_props);
                    total_bytes = total_bytes.saturating_add(ev_bytes);
                    if total_props > self.limits.max_properties {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_properties",
                            detail: format!("iTIP output properties exceeded {}", self.limits.max_properties),
                        });
                    }
                    if total_bytes > self.limits.max_input_bytes {
                        return Err(VObjectError::LimitExceeded {
                            limit: "max_input_bytes",
                            detail: format!(
                                "iTIP output size exceeded {} bytes",
                                self.limits.max_input_bytes
                            ),
                        });
                    }
                    let mut cur_ev = src_ev.clone();
                    if inst.id == "master" {
                        let exceptions: Vec<String> = event_info
                            .instances
                            .keys()
                            .filter(|k| !new_ids.contains(&k.as_str()))
                            .cloned()
                            .collect();
                        if !exceptions.is_empty() {
                            let exc_bytes: usize = exceptions.iter().map(String::len).sum();
                            total_props = total_props.saturating_add(1);
                            total_bytes = total_bytes.saturating_add(exc_bytes.saturating_add(32));
                            if total_props > self.limits.max_properties {
                                return Err(VObjectError::LimitExceeded {
                                    limit: "max_properties",
                                    detail: format!(
                                        "iTIP output properties exceeded {}",
                                        self.limits.max_properties
                                    ),
                                });
                            }
                            if total_bytes > self.limits.max_input_bytes {
                                return Err(VObjectError::LimitExceeded {
                                    limit: "max_input_bytes",
                                    detail: format!(
                                        "iTIP output size exceeded {} bytes",
                                        self.limits.max_input_bytes
                                    ),
                                });
                            }
                            if let Some(exd) = cur_ev.first_property_mut("EXDATE") {
                                let mut parts = exd.parts();
                                parts.extend(exceptions);
                                exd.value = crate::model::PropertyValue::Parts(parts);
                            } else {
                                let mut exd = Property::from_parts("EXDATE", exceptions, ValueType::DateTime);
                                if let Some(tzid) = cur_ev
                                    .first_property("DTSTART")
                                    .and_then(|p| p.param_value("TZID"))
                                {
                                    exd.set_param("TZID", tzid);
                                }
                                cur_ev.add_property(exd);
                            }
                        }
                        if let Some(org) = cur_ev.first_property_mut("ORGANIZER") {
                            org.remove_param("SCHEDULE-FORCE-SEND");
                            org.remove_param("SCHEDULE-STATUS");
                        }
                        for ch in &mut cur_ev.children {
                            if let Child::Property(p) = ch
                                && p.name == "ATTENDEE"
                            {
                                p.remove_param("SCHEDULE-FORCE-SEND");
                                p.remove_param("SCHEDULE-STATUS");
                                if p.param("PARTSTAT").is_none() {
                                    p.set_param("PARTSTAT", "NEEDS-ACTION");
                                }
                            }
                        }
                    }
                    cur_ev.set_property(Property::new("DTSTAMP", now_utc_ical(), ValueType::DateTime));
                    ical_msg.root.add_component(cur_ev);
                }
                ("REQUEST".to_owned(), sig)
            };

            messages.push(ITipMessage {
                uid: event_info.uid.clone(),
                component: "VEVENT".to_owned(),
                method: Some(method),
                sequence: event_info.sequence,
                sender: organizer.clone(),
                sender_name: event_info.organizer_name.clone(),
                recipient: href,
                recipient_name: name,
                schedule_status: None,
                message: ical_msg,
                significant_change: significant,
            });
        }

        Ok(messages)
    }

    fn parse_event_for_attendee(
        &self,
        calendar: &Document,
        event_info: &EventInfo,
        old_info: &EventInfo,
        attendee_href: &str,
    ) -> Result<Vec<ITipMessage>, VObjectError> {
        if self.schedule_agent_server_rules && event_info.organizer_schedule_agent == "CLIENT" {
            return Ok(Vec::new());
        }
        if event_info.status.as_deref() == Some("CANCELLED") {
            return Ok(Vec::new());
        }

        let mut inst_order: Vec<String> = Vec::new();
        let mut inst_map: HashMap<String, (Option<String>, Option<String>)> = HashMap::new();

        if let Some(old_att) = old_info.attendees.get(attendee_href) {
            for inst in &old_att.instances {
                inst_order.push(inst.id.clone());
                inst_map.insert(inst.id.clone(), (Some(inst.partstat.clone()), None));
            }
        }
        if let Some(new_att) = event_info.attendees.get(attendee_href) {
            for inst in &new_att.instances {
                if let Some(entry) = inst_map.get_mut(&inst.id) {
                    entry.1 = Some(inst.partstat.clone());
                } else {
                    inst_order.push(inst.id.clone());
                    inst_map.insert(inst.id.clone(), (None, Some(inst.partstat.clone())));
                }
            }
        }

        if inst_map
            .get("master")
            .is_some_and(|(_, new_s)| new_s.as_deref() != Some("DECLINED"))
        {
            for ex in &event_info.exdate {
                if !old_info.exdate.contains(ex) {
                    if let Some(entry) = inst_map.get_mut(ex) {
                        entry.1 = Some("DECLINED".to_owned());
                    } else {
                        inst_order.push(ex.clone());
                        inst_map.insert(ex.clone(), (None, Some("DECLINED".to_owned())));
                    }
                }
            }
        }

        let organizer = event_info.organizer.clone().unwrap_or_default();
        let sender_name = event_info
            .attendees
            .get(attendee_href)
            .and_then(|a| a.name.clone());

        let mut ical_msg = Document::new_vcalendar();
        ical_msg
            .root
            .set_property(Property::new("METHOD", "REPLY", ValueType::FlatText));
        for vtz in calendar.root.select_components("VTIMEZONE") {
            ical_msg.root.add_component(vtz.clone());
        }

        let top_summary = calendar
            .root
            .first_component("VEVENT")
            .and_then(|e| e.first_property("SUMMARY"))
            .map(Property::value_string)
            .unwrap_or_default();

        let mut has_reply = false;
        for id in inst_order {
            let Some((old_st, new_st)) = inst_map.get(&id) else {
                continue;
            };
            if old_st == new_st && event_info.organizer_force_send.as_deref() != Some("REPLY") {
                continue;
            }
            let mut ev = Component::new("VEVENT");
            ev.add_property(Property::new("UID", event_info.uid.clone(), ValueType::FlatText));
            ev.add_property(Property::new("DTSTAMP", now_utc_ical(), ValueType::DateTime));
            if let Some(seq) = event_info.sequence {
                ev.add_property(Property::new("SEQUENCE", seq.to_string(), ValueType::Integer));
            }

            if let Some(inst_obj) = event_info.instances.get(&id) {
                if let Some(ds) = inst_obj.first_property("DTSTART") {
                    ev.add_property(ds.clone());
                }
                if let Some(de) = inst_obj.first_property("DTEND") {
                    ev.add_property(de.clone());
                } else if let Some(dur) = inst_obj.first_property("DURATION") {
                    ev.add_property(dur.clone());
                }
                if let Some(s) = inst_obj.first_property("SUMMARY") {
                    ev.add_property(Property::new("SUMMARY", s.value_string(), ValueType::FlatText));
                } else if !top_summary.is_empty() {
                    ev.add_property(Property::new("SUMMARY", top_summary.clone(), ValueType::FlatText));
                }
            } else {
                if let ParsedDateOrDuration::DateTime(dt) =
                    DateTimeParser::parse(&id, event_info.timezone.as_ref())?
                {
                    let mut ds = Property::new("DTSTART", "", ValueType::DateTime);
                    if id.len() <= 8 {
                        ds.set_param("VALUE", "DATE");
                    }
                    ds.set_datetimes(&[dt], false);
                    ev.add_property(ds);
                }
                if !top_summary.is_empty() {
                    ev.add_property(Property::new("SUMMARY", top_summary.clone(), ValueType::FlatText));
                }
            }

            if id != "master"
                && let ParsedDateOrDuration::DateTime(dt) =
                    DateTimeParser::parse(&id, event_info.timezone.as_ref())?
            {
                let mut rid = Property::new("RECURRENCE-ID", "", ValueType::DateTime);
                if id.len() <= 8 {
                    rid.set_param("VALUE", "DATE");
                }
                rid.set_datetimes(&[dt], false);
                ev.add_property(rid);
            }

            let mut org = Property::new("ORGANIZER", organizer.clone(), ValueType::CalAddress);
            if let Some(ref cn) = event_info.organizer_name {
                org.set_param("CN", cn.clone());
            }
            ev.add_property(org);

            let mut att = Property::new("ATTENDEE", attendee_href.to_owned(), ValueType::CalAddress);
            if let Some(ns) = new_st {
                att.set_param("PARTSTAT", ns.clone());
            }
            if let Some(ref cn) = sender_name {
                att.set_param("CN", cn.clone());
            }
            ev.add_property(att);
            ical_msg.root.add_component(ev);
            has_reply = true;
        }

        if !has_reply {
            return Ok(Vec::new());
        }

        Ok(vec![ITipMessage {
            uid: event_info.uid.clone(),
            component: "VEVENT".to_owned(),
            method: Some("REPLY".to_owned()),
            sequence: event_info.sequence,
            sender: attendee_href.to_owned(),
            sender_name,
            recipient: organizer,
            recipient_name: event_info.organizer_name.clone(),
            schedule_status: None,
            message: ical_msg,
            significant_change: true,
        }])
    }

    fn parse_event_info(&self, calendar: &Document) -> Result<EventInfo, VObjectError> {
        let mut info = EventInfo {
            organizer_schedule_agent: "SERVER".to_owned(),
            ..EventInfo::default()
        };
        let mut sig_parts: Vec<String> = Vec::new();
        let mut uid_opt: Option<String> = None;

        for ev in calendar.root.select_components("VEVENT") {
            let ev_uid = ev
                .first_property("UID")
                .map(Property::value_string)
                .unwrap_or_default();
            match &uid_opt {
                None => uid_opt = Some(ev_uid.clone()),
                Some(u) if u != &ev_uid => {
                    return Err(VObjectError::ITip(
                        "If a calendar contained more than one event, they must have the same UID."
                            .to_owned(),
                    ));
                }
                _ => {}
            }

            let Some(dtstart) = ev.first_property("DTSTART") else {
                return Err(VObjectError::ITip(
                    "An event MUST have a DTSTART property.".to_owned(),
                ));
            };

            if let Some(org) = ev.first_property("ORGANIZER") {
                let norm = org.normalized_cal_address();
                match &info.organizer {
                    None => {
                        info.organizer = Some(norm);
                        info.organizer_name = org.param_value("CN");
                    }
                    Some(existing) if !existing.eq_ignore_ascii_case(&norm) => {
                        return Err(VObjectError::SameOrganizerForAllComponents);
                    }
                    _ => {}
                }
                info.organizer_force_send = org
                    .param_value("SCHEDULE-FORCE-SEND")
                    .map(|s| s.to_ascii_uppercase());
                info.organizer_schedule_agent = org
                    .param_value("SCHEDULE-AGENT")
                    .map(|s| s.to_ascii_uppercase())
                    .unwrap_or_else(|| "SERVER".to_owned());
            }

            if info.sequence.is_none()
                && let Some(seq) = ev.first_property("SEQUENCE")
            {
                info.sequence = seq.value_string().parse::<i64>().ok();
            }

            for exd in ev.select_properties("EXDATE") {
                info.exdate.extend(exd.parts());
            }
            info.exdate.sort();

            let mut rrule_parts: Vec<String> = Vec::new();
            for rr in ev.select_properties("RRULE") {
                if let Some(pairs) = rr.as_recur_parts() {
                    for (k, vs) in pairs {
                        if k == "INTERVAL" && vs.len() == 1 && vs[0] == "1" {
                            continue;
                        }
                        rrule_parts.push(format!("{k}={}", vs.join(",")));
                    }
                }
            }
            rrule_parts.sort();

            if let Some(st) = ev.first_property("STATUS") {
                info.status = Some(st.value_string().to_ascii_uppercase());
            }

            let recur_id = ev
                .first_property("RECURRENCE-ID")
                .map(Property::value_string)
                .unwrap_or_else(|| "master".to_owned());

            if info.timezone.is_none() {
                let src = if recur_id == "master" {
                    Some(dtstart)
                } else {
                    ev.first_property("RECURRENCE-ID")
                };
                if let Some(p) = src
                    && let Some(dt) = p.get_datetime(None, Some(&calendar.root))?
                {
                    info.timezone = Some(dt.time_zone().clone());
                }
            }

            info.instances.insert(recur_id.clone(), ev.clone());

            for att in ev.select_properties("ATTENDEE") {
                if self.schedule_agent_server_rules
                    && att
                        .param_value("SCHEDULE-AGENT")
                        .is_some_and(|s| s.eq_ignore_ascii_case("CLIENT"))
                {
                    continue;
                }
                let href = att.normalized_cal_address();
                let partstat = att
                    .param_value("PARTSTAT")
                    .map(|s| s.to_ascii_uppercase())
                    .unwrap_or_else(|| "NEEDS-ACTION".to_owned());
                let force_send = att
                    .param_value("SCHEDULE-FORCE-SEND")
                    .map(|s| s.to_ascii_uppercase());
                let cn = att.param_value("CN");

                if let Some(existing) = info.attendees.get_mut(&href) {
                    if let Some(inst) = existing.instances.iter_mut().find(|i| i.id == recur_id) {
                        inst.partstat = partstat;
                    } else {
                        existing.instances.push(AttendeeInstance {
                            id: recur_id.clone(),
                            partstat,
                        });
                    }
                    if force_send.is_some() {
                        existing.force_send = force_send;
                    }
                } else {
                    info.attendees_order.push(href.clone());
                    info.attendees.insert(
                        href.clone(),
                        AttendeeInfo {
                            href,
                            name: cn,
                            force_send,
                            instances: vec![AttendeeInstance {
                                id: recur_id.clone(),
                                partstat,
                            }],
                        },
                    );
                }
            }

            let mut ev_sig = String::new();
            for prop_name in &self.significant_change_properties {
                let matches = ev.select_properties(prop_name);
                if matches.is_empty() {
                    continue;
                }
                ev_sig.push_str(prop_name);
                ev_sig.push(':');
                if prop_name == "EXDATE" {
                    ev_sig.push_str(&info.exdate.join(","));
                    ev_sig.push(';');
                } else if prop_name == "RRULE" {
                    ev_sig.push_str(&rrule_parts.join(","));
                    ev_sig.push(';');
                } else {
                    for p in matches {
                        ev_sig.push_str(&p.value_string());
                        ev_sig.push(';');
                    }
                }
            }
            sig_parts.push(ev_sig);
        }

        sig_parts.sort();
        info.uid = uid_opt.unwrap_or_default();
        info.significant_change_key = sig_parts.concat();
        Ok(info)
    }
}
