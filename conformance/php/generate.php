<?php
declare(strict_types=1);

require __DIR__ . '/vendor/autoload.php';

use Sabre\VObject\BirthdayCalendarGenerator;
use Sabre\VObject\Component\VCalendar;
use Sabre\VObject\Component\VCard;
use Sabre\VObject\DateTimeParser;
use Sabre\VObject\FreeBusyData;
use Sabre\VObject\FreeBusyGenerator;
use Sabre\VObject\ITip\Broker;
use Sabre\VObject\ITip\Message;
use Sabre\VObject\Parameter;
use Sabre\VObject\Parser\MimeDir;
use Sabre\VObject\Reader;
use Sabre\VObject\Recur\EventIterator;
use Sabre\VObject\Recur\RDateIterator;
use Sabre\VObject\Recur\RRuleIterator;
use Sabre\VObject\Splitter\ICalendar as ICalendarSplitter;
use Sabre\VObject\Splitter\VCard as VCardSplitter;
use Sabre\VObject\StringUtil;
use Sabre\VObject\TimeZoneUtil;
use Sabre\VObject\UUIDUtil;
use Sabre\VObject\Writer;

date_default_timezone_set('UTC');

$casesDir = dirname(__DIR__) . '/cases';
$fixturesDir = dirname(__DIR__) . '/fixtures';

if (!is_dir($fixturesDir)) {
    mkdir($fixturesDir, 0755, true);
}

$lockData = json_decode(file_get_contents(__DIR__ . '/composer.lock'), true, 512, JSON_THROW_ON_ERROR);
$packages = [];
foreach ($lockData['packages'] as $pkg) {
    $packages[$pkg['name']] = $pkg['version'];
}
ksort($packages);

function decodeInput(array $case): string
{
    if (isset($case['input_hex'])) {
        return hex2bin($case['input_hex']);
    }
    $s = (string) ($case['input'] ?? '');
    if (!empty($case['input_utf8_bom'])) {
        $s = "\xEF\xBB\xBF" . $s;
    }
    return $s;
}

function normalizeDynamic(string $serialized, bool $normalizeDtstamp = false, bool $normalizeUid = false): string
{
    if ($normalizeDtstamp) {
        $serialized = preg_replace('/^DTSTAMP:\d{8}T\d{6}Z\r\n/m', "DTSTAMP:<DYNAMIC_DTSTAMP>\r\n", $serialized);
    }
    if ($normalizeUid) {
        $serialized = preg_replace(
            '/^UID:(?:sabre-vobject-)?[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}\r\n/mi',
            "UID:<DYNAMIC_UID>\r\n",
            $serialized
        );
    }
    return $serialized;
}

function formatDt(\DateTimeInterface $dt): string
{
    $tzName = $dt->getTimezone()->getName();
    if ($tzName === 'Z') {
        $tzName = 'UTC';
    }
    return $dt->format('Y-m-d\TH:i:sP') . '[' . $tzName . ']';
}

function runCase(array $case): array
{
    $op = $case['op'];

    switch ($op) {
        case 'read_serialize': {
            $input = decodeInput($case);
            $options = (int) ($case['options'] ?? 0);
            $doc = Reader::read($input, $options);
            return [
                'document_type' => $doc->getDocumentType(),
                'serialized' => Writer::write($doc),
            ];
        }

        case 'read_serialize_inspect': {
            $input = decodeInput($case);
            $options = (int) ($case['options'] ?? 0);
            $doc = Reader::read($input, $options);
            $target = $doc;
            if (!empty($case['inspect_component'])) {
                $target = $doc->{$case['inspect_component']};
            }
            $prop = $target->{$case['inspect_property']};
            $params = [];
            foreach ($prop->parameters() as $k => $p) {
                $params[$k] = [
                    'value' => $p->getValue(),
                    'parts' => $p->getParts(),
                    'no_name' => $p->noName,
                ];
            }
            return [
                'document_type' => $doc->getDocumentType(),
                'serialized' => Writer::write($doc),
                'property_value' => $prop->getValue(),
                'property_parts' => $prop->getParts(),
                'property_value_type' => $prop->getValueType(),
                'parameters' => $params,
            ];
        }

        case 'select_test': {
            $doc = Reader::read(decodeInput($case));
            $results = [];
            foreach ($case['queries'] as $q) {
                $matches = [];
                foreach ($doc->select($q) as $node) {
                    $matches[] = ($node->group !== null ? $node->group . '.' : '') . $node->name . ':' . $node->getValue();
                }
                $results[$q] = $matches;
            }
            return [
                'serialized' => Writer::write($doc),
                'select' => $results,
            ];
        }

        case 'read_error': {
            try {
                Reader::read(decodeInput($case), (int) ($case['options'] ?? 0));
                return ['error' => false];
            } catch (\Throwable $e) {
                return [
                    'error' => true,
                    'exception' => (new \ReflectionClass($e))->getShortName(),
                    'message' => $e->getMessage(),
                ];
            }
        }

        case 'unescape_value': {
            $res = MimeDir::unescapeValue($case['input'], $case['delimiter']);
            return ['result' => $res];
        }

        case 'inspect_value_types': {
            $doc = Reader::read(decodeInput($case));
            $out = [];
            foreach ($doc->VEVENT->children() as $prop) {
                $entry = [
                    'name' => $prop->name,
                    'value_type' => $prop->getValueType(),
                    'raw' => $prop->getRawMimeDirValue(),
                    'value' => $prop->getValue(),
                ];
                if ($prop->name === 'ORGANIZER') {
                    $entry['normalized'] = $prop->getNormalizedValue();
                }
                if ($prop->name === 'ATTACH') {
                    $entry['binary_hex'] = bin2hex((string) $prop->getValue());
                    $entry['value'] = '<binary>';
                }
                if ($prop->name === 'RRULE') {
                    $entry['parts'] = $prop->getParts();
                }
                $out[] = $entry;
            }
            return [
                'event_props' => $out,
                'serialized' => Writer::write($doc),
            ];
        }

        case 'inspect_vcard_types': {
            $doc = Reader::read(decodeInput($case));
            $out = [];
            foreach ($doc->children() as $prop) {
                $out[] = [
                    'name' => $prop->name,
                    'value_type' => $prop->getValueType(),
                    'raw' => $prop->getRawMimeDirValue(),
                ];
            }
            return [
                'document_type' => $doc->getDocumentType(),
                'props' => $out,
                'serialized' => Writer::write($doc),
            ];
        }

        case 'guess_param_names': {
            $out = [];
            foreach ($case['values'] as $v) {
                $out[$v] = Parameter::guessParameterNameByValue($v);
            }
            return ['guessed' => $out];
        }

        case 'mimedir_to_json': {
            $doc = Reader::read(decodeInput($case));
            return [
                'json' => json_decode(Writer::writeJson($doc), false, 512, JSON_THROW_ON_ERROR),
            ];
        }

        case 'json_to_mimedir': {
            $doc = Reader::readJson($case['input']);
            return [
                'document_type' => $doc->getDocumentType(),
                'serialized' => Writer::write($doc),
                'json' => json_decode(Writer::writeJson($doc), false, 512, JSON_THROW_ON_ERROR),
            ];
        }

        case 'json_read_error': {
            try {
                Reader::readJson($case['input']);
                return ['error' => false];
            } catch (\Throwable $e) {
                return [
                    'error' => true,
                    'exception' => (new \ReflectionClass($e))->getShortName(),
                ];
            }
        }

        case 'mimedir_to_xml': {
            $doc = Reader::read(decodeInput($case));
            return [
                'xml' => Writer::writeXml($doc),
            ];
        }

        case 'xml_to_mimedir': {
            $doc = Reader::readXML($case['input']);
            return [
                'document_type' => $doc->getDocumentType(),
                'serialized' => Writer::write($doc),
            ];
        }

        case 'xml_read_error': {
            try {
                Reader::readXML($case['input']);
                return ['error' => false];
            } catch (\Throwable $e) {
                return [
                    'error' => true,
                    'exception' => (new \ReflectionClass($e))->getShortName(),
                ];
            }
        }

        case 'validate': {
            $doc = Reader::read(decodeInput($case), (int) ($case['read_options'] ?? 0));
            $warnings = $doc->validate((int) $case['options']);
            $out = [];
            foreach ($warnings as $w) {
                $out[] = [
                    'level' => $w['level'],
                    'message' => $w['message'],
                    'node_name' => $w['node']->name,
                ];
            }
            $isRepair = (((int) $case['options']) & 1) !== 0;
            return [
                'warnings' => $out,
                'serialized' => normalizeDynamic(Writer::write($doc), $isRepair, $isRepair),
            ];
        }

        case 'vcard_convert': {
            /** @var VCard $doc */
            $doc = Reader::read(decodeInput($case));
            $converted = $doc->convert((int) $case['target']);
            return [
                'document_type' => $converted->getDocumentType(),
                'serialized' => Writer::write($converted),
            ];
        }

        case 'vcard_convert_error': {
            /** @var VCard $doc */
            $doc = Reader::read(decodeInput($case));
            try {
                $doc->convert((int) $case['target']);
                return ['error' => false];
            } catch (\Throwable $e) {
                return [
                    'error' => true,
                    'exception' => (new \ReflectionClass($e))->getShortName(),
                ];
            }
        }

        case 'vcard_lookup': {
            /** @var VCard $doc */
            $doc = Reader::read(decodeInput($case));
            $pref = [];
            foreach ($case['preferred'] as $p) {
                $node = $doc->preferred($p);
                $pref[$p] = $node?->getValue();
            }
            $byType = [];
            foreach ($case['by_type'] as [$p, $t]) {
                $node = $doc->getByType($p, $t);
                $byType["$p:$t"] = $node?->getValue();
            }
            $byTypes = [];
            foreach ($case['by_types'] as [$p, $ts]) {
                $node = $doc->getByTypes($p, $ts);
                $byTypes[$p . ':' . implode(',', $ts)] = $node?->getValue();
            }
            return [
                'preferred' => $pref,
                'by_type' => $byType,
                'by_types' => $byTypes,
            ];
        }

        case 'dt_parse_datetime': {
            $tz = $case['tz'] !== null ? new \DateTimeZone($case['tz']) : null;
            $dt = DateTimeParser::parseDateTime($case['input'], $tz);
            return ['formatted' => formatDt($dt), 'timestamp' => $dt->getTimestamp()];
        }

        case 'dt_parse_date': {
            $tz = $case['tz'] !== null ? new \DateTimeZone($case['tz']) : null;
            $dt = DateTimeParser::parseDate($case['input'], $tz);
            return ['formatted' => formatDt($dt), 'timestamp' => $dt->getTimestamp()];
        }

        case 'dt_parse_duration': {
            $iv = DateTimeParser::parseDuration($case['input']);
            $asStr = DateTimeParser::parseDurationAsString($case['input']);
            return [
                'days' => $iv->d,
                'hours' => $iv->h,
                'minutes' => $iv->i,
                'seconds' => $iv->s,
                'invert' => (bool) $iv->invert,
                'as_string' => $asStr,
            ];
        }

        case 'dt_parse_error': {
            try {
                DateTimeParser::{$case['method']}($case['input']);
                return ['error' => false];
            } catch (\Throwable $e) {
                return ['error' => true, 'exception' => (new \ReflectionClass($e))->getShortName()];
            }
        }

        case 'dt_parse_vcard_datetime': {
            $out = [];
            foreach ($case['inputs'] as $in) {
                $out[$in] = DateTimeParser::parseVCardDateTime($in);
            }
            return ['parsed' => $out];
        }

        case 'dt_parse_vcard_time': {
            $out = [];
            foreach ($case['inputs'] as $in) {
                $out[$in] = DateTimeParser::parseVCardTime($in);
            }
            return ['parsed' => $out];
        }

        case 'dt_parse_vcard_date_and_or_time': {
            $out = [];
            foreach ($case['inputs'] as $in) {
                $out[$in] = DateTimeParser::parseVCardDateAndOrTime($in);
            }
            return ['parsed' => $out];
        }

        case 'tz_resolve': {
            $out = [];
            foreach ($case['cases'] as $c) {
                $tz = TimeZoneUtil::getTimeZone($c['tzid'], null, (bool) $c['fail']);
                $out[$c['tzid']] = $tz->getName();
            }
            return ['resolved' => $out];
        }

        case 'tz_resolve_vcal': {
            $doc = Reader::read(decodeInput($case));
            $out = [];
            foreach ($case['tzids'] as $tzid) {
                $tz = TimeZoneUtil::getTimeZone($tzid, $doc, true);
                $out[$tzid] = $tz->getName();
            }
            return ['resolved' => $out];
        }

        case 'tz_resolve_error': {
            try {
                TimeZoneUtil::getTimeZone($case['tzid'], null, true);
                return ['error' => false];
            } catch (\Throwable $e) {
                return ['error' => true, 'exception' => (new \ReflectionClass($e))->getShortName()];
            }
        }

        case 'rrule_iter': {
            $tz = new \DateTimeZone($case['tz']);
            $start = new \DateTimeImmutable($case['start'], $tz);
            $it = new RRuleIterator($case['rrule'], $start);
            if (!empty($case['fast_forward'])) {
                $it->fastForward(new \DateTimeImmutable($case['fast_forward'], $tz));
            }
            $dates = [];
            $limit = (int) $case['limit'];
            while ($it->valid() && count($dates) < $limit) {
                $dates[] = formatDt($it->current());
                $it->next();
            }
            return [
                'is_infinite' => $it->isInfinite(),
                'occurrences' => $dates,
            ];
        }

        case 'rrule_errors': {
            $start = new \DateTimeImmutable('2026-01-01T00:00:00Z');
            $out = [];
            foreach ($case['rrules'] as $rr) {
                try {
                    new RRuleIterator($rr, $start);
                    $out[$rr] = false;
                } catch (\Throwable) {
                    $out[$rr] = true;
                }
            }
            return ['errors' => $out];
        }

        case 'rdate_iter': {
            $tz = new \DateTimeZone($case['tz']);
            $start = new \DateTimeImmutable($case['start'], $tz);
            $it = new RDateIterator($case['rdates'], $start);
            $all = [];
            foreach ($it as $dt) {
                $all[] = formatDt($dt);
            }
            $it->rewind();
            $it->fastForward(new \DateTimeImmutable($case['fast_forward'], $tz));
            $afterFf = [];
            while ($it->valid()) {
                $afterFf[] = formatDt($it->current());
                $it->next();
            }
            return [
                'is_infinite' => $it->isInfinite(),
                'all' => $all,
                'after_fast_forward' => $afterFf,
            ];
        }

        case 'event_iter': {
            /** @var VCalendar $doc */
            $doc = Reader::read(decodeInput($case));
            $tz = new \DateTimeZone($case['tz']);
            $it = new EventIterator($doc, $case['uid'], $tz);
            $items = [];
            $limit = (int) $case['limit'];
            while ($it->valid() && count($items) < $limit) {
                $ev = $it->getEventObject();
                $items[] = [
                    'start' => formatDt($it->getDtStart()),
                    'end' => formatDt($it->getDtEnd()),
                    'summary' => (string) $ev->SUMMARY,
                    'recurrence_id' => isset($ev->{'RECURRENCE-ID'}) ? (string) $ev->{'RECURRENCE-ID'} : null,
                ];
                $it->next();
            }
            return [
                'is_infinite' => $it->isInfinite(),
                'instances' => $items,
            ];
        }

        case 'event_iter_error': {
            /** @var VCalendar $doc */
            $doc = Reader::read(decodeInput($case));
            try {
                new EventIterator($doc, $case['uid']);
                return ['error' => false];
            } catch (\Throwable $e) {
                return ['error' => true, 'exception' => (new \ReflectionClass($e))->getShortName()];
            }
        }

        case 'vcalendar_expand': {
            /** @var VCalendar $doc */
            $doc = Reader::read(decodeInput($case));
            $tz = new \DateTimeZone($case['tz']);
            $expanded = $doc->expand(
                new \DateTimeImmutable($case['start'], $tz),
                new \DateTimeImmutable($case['end'], $tz),
                $tz
            );
            return [
                'serialized' => Writer::write($expanded),
            ];
        }

        case 'component_queries': {
            /** @var VCalendar $doc */
            $doc = Reader::read(decodeInput($case));
            $start = new \DateTimeImmutable($case['range_start']);
            $end = new \DateTimeImmutable($case['range_end']);
            $baseNames = array_map(fn ($c) => $c->name . ':' . (string) $c->UID, $doc->getBaseComponents());
            $byUidCount = count($doc->getByUID('q-evt@example.test'));
            $vevent = $doc->getBaseComponent('VEVENT');
            $valarm = $vevent->VALARM;
            $vtodo = $doc->getBaseComponent('VTODO');
            $vjournal = $doc->getBaseComponent('VJOURNAL');
            $vfb = $doc->getBaseComponent('VFREEBUSY');
            $vavail = $doc->getBaseComponent('VAVAILABILITY');
            $avail = $vavail->AVAILABLE;
            [$vaStart, $vaEnd] = $vavail->getEffectiveStartEnd();
            [$aStart, $aEnd] = $avail->getEffectiveStartEnd();
            return [
                'base_components' => $baseNames,
                'by_uid_count' => $byUidCount,
                'vevent_in_range' => $vevent->isInTimeRange($start, $end),
                'valarm_trigger' => formatDt($valarm->getEffectiveTriggerTime()),
                'valarm_in_range' => $valarm->isInTimeRange($start, $end),
                'vtodo_in_range' => $vtodo->isInTimeRange($start, $end),
                'vjournal_in_range' => $vjournal->isInTimeRange($start, $end),
                'vfb_free_busy_slot' => $vfb->isFree(new \DateTimeImmutable('2026-01-10T10:00:00Z'), new \DateTimeImmutable('2026-01-10T11:00:00Z')),
                'vfb_free_open_slot' => $vfb->isFree(new \DateTimeImmutable('2026-01-10T13:00:00Z'), new \DateTimeImmutable('2026-01-10T14:00:00Z')),
                'vavail_in_range' => $vavail->isInTimeRange($start, $end),
                'vavail_effective' => [formatDt($vaStart), formatDt($vaEnd)],
                'avail_effective' => [formatDt($aStart), formatDt($aEnd)],
            ];
        }

        case 'freebusy_data': {
            $fb = new FreeBusyData((int) $case['start'], (int) $case['end']);
            foreach ($case['adds'] as [$s, $e, $t]) {
                $fb->add((int) $s, (int) $e, (string) $t);
            }
            return ['data' => $fb->getData()];
        }

        case 'freebusy_generate': {
            $tz = new \DateTimeZone($case['tz']);
            $gen = new FreeBusyGenerator(
                new \DateTimeImmutable($case['start'], $tz),
                new \DateTimeImmutable($case['end'], $tz),
                $case['objects'],
                $tz
            );
            if (!empty($case['vavailability'])) {
                $gen->setVAvailability(Reader::read($case['vavailability']));
            }
            $res = $gen->getResult();
            return [
                'serialized' => normalizeDynamic(Writer::write($res), true, false),
            ];
        }

        case 'birthday_generate': {
            $gen = new BirthdayCalendarGenerator($case['cards']);
            if (!empty($case['format'])) {
                $gen->setFormat($case['format']);
            }
            $res = $gen->getResult();
            return [
                'serialized' => normalizeDynamic(Writer::write($res), true, true),
            ];
        }

        case 'split_ical': {
            $splitter = new ICalendarSplitter($case['input']);
            $parts = [];
            while ($obj = $splitter->getNext()) {
                $parts[] = Writer::write($obj);
            }
            return ['parts' => $parts];
        }

        case 'split_vcard': {
            $splitter = new VCardSplitter($case['input']);
            $parts = [];
            while ($obj = $splitter->getNext()) {
                $parts[] = Writer::write($obj);
            }
            return ['parts' => $parts];
        }

        case 'string_uuid': {
            $utf8 = [];
            foreach ($case['utf8_hex_inputs'] as $hex) {
                $raw = hex2bin($hex);
                $utf8[$hex] = [
                    'is_utf8' => StringUtil::isUTF8($raw),
                    'converted' => StringUtil::convertToUTF8($raw),
                ];
            }
            $uuids = [];
            foreach ($case['uuids'] as $u) {
                $uuids[$u] = UUIDUtil::validateUUID($u);
            }
            return ['utf8' => $utf8, 'uuids' => $uuids];
        }

        case 'itip_parse_event': {
            $broker = new Broker();
            $msgs = $broker->parseEvent($case['new_calendar'], $case['user'], $case['old_calendar']);
            $out = [];
            foreach ($msgs as $m) {
                $out[] = [
                    'uid' => $m->uid,
                    'component' => $m->component,
                    'method' => $m->method,
                    'sequence' => $m->sequence,
                    'sender' => $m->sender,
                    'sender_name' => $m->senderName !== null ? (string) $m->senderName : null,
                    'recipient' => $m->recipient,
                    'recipient_name' => $m->recipientName !== null ? (string) $m->recipientName : null,
                    'significant_change' => $m->significantChange,
                    'serialized' => normalizeDynamic(Writer::write($m->message), true, false),
                ];
            }
            return ['messages' => $out];
        }

        case 'itip_process_message': {
            $broker = new Broker();
            $reqMsg = new Message();
            $reqMsg->uid = 'itip-proc@example.test';
            $reqMsg->component = 'VEVENT';
            $reqMsg->method = 'REQUEST';
            $reqMsg->sequence = 1;
            $reqMsg->sender = $case['organizer'];
            $reqMsg->recipient = $case['attendee'];
            $reqMsg->message = Reader::read($case['invite']);
            $reqMsg->scheduleStatus = '1.2;Delivered';
            $afterReq = $broker->processMessage($reqMsg, null);

            $repMsg = new Message();
            $repMsg->uid = 'itip-proc@example.test';
            $repMsg->component = 'VEVENT';
            $repMsg->method = 'REPLY';
            $repMsg->sequence = 1;
            $repMsg->sender = $case['attendee'];
            $repMsg->recipient = $case['organizer'];
            $repMsg->message = Reader::read($case['reply']);
            $afterRep = $broker->processMessage($repMsg, clone $afterReq);

            $cancelMsg = new Message();
            $cancelMsg->uid = 'itip-proc@example.test';
            $cancelMsg->component = 'VEVENT';
            $cancelMsg->method = 'CANCEL';
            $cancelMsg->sequence = 2;
            $cancelMsg->sender = $case['organizer'];
            $cancelMsg->recipient = $case['attendee'];
            $afterCancel = $broker->processMessage($cancelMsg, clone $afterReq);

            return [
                'schedule_status_code' => $reqMsg->getScheduleStatus(),
                'after_request' => Writer::write($afterReq),
                'after_reply' => Writer::write($afterRep),
                'after_cancel' => Writer::write($afterCancel),
            ];
        }

        default:
            throw new \RuntimeException('Unknown op: ' . $op);
    }
}

$caseFiles = glob($casesDir . '/*.json');
sort($caseFiles);
$totalCases = 0;

foreach ($caseFiles as $caseFile) {
    $spec = json_decode(file_get_contents($caseFile), true, 512, JSON_THROW_ON_ERROR);
    $group = $spec['group'];
    $results = [];

    foreach ($spec['cases'] as $case) {
        $results[$case['id']] = [
            'ability' => $case['ability'],
            'expected' => runCase($case),
        ];
        ++$totalCases;
    }

    $fixture = [
        'provenance' => [
            'php' => PHP_MAJOR_VERSION . '.' . PHP_MINOR_VERSION,
            'packages' => $packages,
            'generator' => 'conformance/php/generate.php',
        ],
        'group' => $group,
        'cases' => $results,
    ];

    $outPath = $fixturesDir . '/' . $group . '.json';
    file_put_contents(
        $outPath,
        json_encode($fixture, JSON_PRETTY_PRINT | JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE) . "\n"
    );
}

fwrite(STDOUT, "Generated {$totalCases} fixtures across " . count($caseFiles) . " groups.\n");
