//! The C6 contract's twenty-five rules.
//!
//! Each rule reads one facet of the fixture through `Ctx` and records its
//! errors; the parent's `RULES` table keeps them in the order the mjs script
//! runs them, so the rule order is one list, not a convention spread across
//! files. The JS-semantics helpers they lean on stay in the parent module.

use super::*;

pub(super) fn r01_schema(ctx: &mut Ctx) {
    if !is_str(ctx.top("schema"), "c6-contract-fixture/1") {
        ctx.err(
            "schema",
            format!(
                "expected {}, got {}",
                show(Some(&Value::from("c6-contract-fixture/1"))),
                show(ctx.top("schema"))
            ),
        );
    }
}

pub(super) fn r02_wire_key(ctx: &mut Ctx) {
    let got = get(ctx.top("wire"), "key");
    if !is_str(got, "channel_gap_ms") {
        ctx.err(
            "wire.key",
            format!(
                "expected \"channel_gap_ms\" (top-level device wire key), got {}",
                show(got)
            ),
        );
    }
}

pub(super) fn r03_outage_key_set(ctx: &mut Ctx) {
    let want = ["away_ms", "back_at_ms", "source"];
    let got = get(ctx.top("wire"), "last_outage_keys");
    if !same_set(got, &want) {
        ctx.err(
            "wire.last_outage_keys",
            format!("expected exactly {}, got {}", want.join(", "), show(got)),
        );
    }
}

pub(super) fn r04_source_enum_set(ctx: &mut Ctx) {
    let want = ["console", "device"];
    let got = get(ctx.top("wire"), "source_values");
    if !same_set(got, &want) {
        ctx.err(
            "wire.source_values",
            format!("expected exactly {}, got {}", want.join(", "), show(got)),
        );
    }
}

pub(super) fn r05_precedence(ctx: &mut Ctx) {
    let got = get(ctx.top("wire"), "precedence");
    if join_values(got, ",") != "console pair,device gap,journal" {
        ctx.err(
            "wire.precedence",
            format!(
                "expected [console pair,device gap,journal] (console wins over device), got {}",
                show(got)
            ),
        );
    }
}

pub(super) fn r06_constants(ctx: &mut Ctx) {
    let c = ctx.top("constants");
    let minute = get(c, "minute_ms");
    if !(is_integer(minute) && num_or_nan(minute) > 0.0) {
        ctx.err(
            "constants.minute_ms",
            format!("expected a positive integer, got {}", show(minute)),
        );
    }
    let minute_f = num_or_nan(minute);
    let day_field = num_or_nan(get(c, "day_ms"));
    let max_field = num_or_nan(get(c, "max_channel_gap_ms"));
    let derived = [
        ("day_ms", 1440.0 * minute_f, "1440 * minute_ms"),
        ("recovery_floor_ms", 5.0 * minute_f, "5 * minute_ms"),
        ("max_channel_gap_ms", 30.0 * day_field, "30 * day_ms"),
        (
            "over_max_channel_gap_ms",
            max_field + 1.0,
            "max_channel_gap_ms + 1",
        ),
    ];
    for (key, want, from) in derived {
        let got = get(c, key);
        if num(got) != Some(want) {
            ctx.err(
                &format!("constants.{key}"),
                format!(
                    "expected {} ({from}), got {}",
                    format_js_number(want),
                    show(got)
                ),
            );
        }
    }
}

pub(super) fn r07_parity_gate(ctx: &mut Ctx) {
    let p = ctx.top("parity_gate");
    if !matches!(get(p, "script_in_tree"), Some(Value::Bool(true))) {
        ctx.err(
            "parity_gate.script_in_tree",
            format!(
                "expected true (a real in-tree gate), got {}",
                show(get(p, "script_in_tree"))
            ),
        );
    }
    if !is_str(get(p, "status"), "active") {
        ctx.err(
            "parity_gate.status",
            format!("expected \"active\", got {}", show(get(p, "status"))),
        );
    }
    if !is_str(get(p, "script"), SCRIPT) {
        ctx.err(
            "parity_gate.script",
            format!(
                "expected {}, got {}",
                show(Some(&Value::from(SCRIPT))),
                show(get(p, "script"))
            ),
        );
    }
}

pub(super) fn r08_return_epoch(ctx: &mut Ctx) {
    let epoch = ctx.sub("return_instant", "epoch_ms");
    if !is_u64(epoch) {
        ctx.err(
            "return_instant.epoch_ms",
            format!(
                "expected a u64 epoch-ms number (never an ISO string), got {}",
                show(epoch)
            ),
        );
    }
}

pub(super) fn r09_return_iso(ctx: &mut Ctx) {
    let r = ctx.top("return_instant");
    let epoch = get(r, "epoch_ms");
    if is_u64(epoch) {
        if let Some(epoch_f) = num(epoch) {
            match iso_from_epoch_ms(epoch_f as i64) {
                Some(expected) => {
                    let iso = get(r, "iso");
                    if !is_str(iso, &expected) {
                        ctx.err(
                            "return_instant.iso",
                            format!(
                                "expected {} from epoch_ms, got {}",
                                show(Some(&Value::from(expected))),
                                show(iso)
                            ),
                        );
                    }
                }
                None => {
                    ctx.err(
                        "return_instant.iso",
                        format!(
                            "expected a valid ISO instant from epoch_ms, got {}",
                            show(get(r, "iso"))
                        ),
                    );
                }
            }
        }
    }
}

pub(super) fn r10_return_title(ctx: &mut Ctx) {
    let t = ctx.sub("return_instant", "web_title");
    let ok =
        matches!(t, Some(Value::String(s)) if s.contains("exactMoment") && s.contains("epoch_ms"));
    if !ok {
        ctx.err(
            "return_instant.web_title",
            format!(
                "expected the exactMoment(epoch_ms) title contract, got {}",
                show(t)
            ),
        );
    }
}

pub(super) fn r11_required_cases(ctx: &mut Ctx) {
    for name in ["both_sources", "restart_inside_gap"] {
        if !has_own(ctx.top("cases"), name) {
            ctx.err(
                &format!("cases.{name}"),
                format!("required case {name} is missing (both-sources / restart contract)"),
            );
        }
    }
}

pub(super) fn r12_boundary_cases(ctx: &mut Ctx) {
    let mut gaps: Vec<Option<&Value>> = Vec::new();
    for (_name, case) in case_entries(ctx) {
        gaps.push(get(Some(case), "channel_gap_ms"));
    }
    let c = ctx.top("constants");
    let max = get(c, "max_channel_gap_ms");
    if !gaps.iter().any(|gap| same_value(*gap, max)) {
        ctx.err(
            "cases",
            format!(
                "no case pins the inclusive max_channel_gap_ms boundary ({})",
                raw(max)
            ),
        );
    }
    let over = get(c, "over_max_channel_gap_ms");
    if !gaps.iter().any(|gap| same_value(*gap, over)) {
        ctx.err(
            "cases",
            format!(
                "no case pins the rejected over_max_channel_gap_ms boundary ({})",
                raw(over)
            ),
        );
    }
}

pub(super) fn r13_case_gap_top_level(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let path = format!("case {name}.channel_gap_ms");
        if !has_own(Some(case), "channel_gap_ms") {
            ctx.err(
                &path,
                "must be a top-level integer on the case (a nested or absent gap is not a device case)"
                    .to_owned(),
            );
        } else {
            let gap = get(Some(case), "channel_gap_ms");
            if !matches!(gap, Some(Value::Null)) && !is_integer(gap) {
                ctx.err(
                    &path,
                    format!(
                        "must be an integer ms or null when rejected, got {}",
                        show(gap)
                    ),
                );
            }
        }
    }
}

pub(super) fn r14_case_accepts_flag(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let accepts = get(Some(case), "console_accepts");
        if !matches!(accepts, Some(Value::Bool(_))) {
            ctx.err(
                &format!("case {name}.console_accepts"),
                format!("expected a boolean, got {}", show(accepts)),
            );
        }
    }
}

pub(super) fn r15_case_gap_acceptance(ctx: &mut Ctx) {
    let max_raw = ctx.sub("constants", "max_channel_gap_ms");
    let max_num = num(max_raw);
    for (name, case) in case_entries(ctx) {
        let accepts = match get(Some(case), "console_accepts") {
            Some(Value::Bool(b)) => *b,
            _ => continue,
        };
        let gap = get(Some(case), "channel_gap_ms");
        let gap_num = num(gap);
        let valid = is_integer(gap)
            && gap_num.is_some_and(|g| g >= 1.0)
            && max_num.is_some_and(|m| gap_num.is_some_and(|g| g <= m));
        if accepts != valid {
            ctx.err(
                &format!("case {name}.console_accepts"),
                format!(
                    "expected {valid} for channel_gap_ms {} (console accepts integers in 1..={}), got {accepts}",
                    show(gap),
                    raw(max_raw)
                ),
            );
        }
    }
}

pub(super) fn r16_case_reject_has_no_outage(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let rejected = matches!(get(Some(case), "console_accepts"), Some(Value::Bool(false)));
        let outage = get(Some(case), "last_outage");
        if rejected && !matches!(outage, Some(Value::Null)) {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "must be null when the gap is rejected (no proved outage), got {}",
                    show(outage)
                ),
            );
        }
    }
}

pub(super) fn r17_case_accept_has_outage(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let accepted = matches!(get(Some(case), "console_accepts"), Some(Value::Bool(true)));
        let outage = get(Some(case), "last_outage");
        if accepted && !matches!(outage, Some(Value::Object(_))) {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "must be a 3-key outage object when the gap is accepted, got {}",
                    show(outage)
                ),
            );
        }
    }
}

pub(super) fn r18_case_outage_key_set(ctx: &mut Ctx) {
    let want_raw = ctx.sub("wire", "last_outage_keys");
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let keys: Vec<String> = outage.keys().cloned().collect();
        let ok = match want_raw {
            Some(Value::Array(want_items)) => {
                if keys.len() != want_items.len() {
                    false
                } else {
                    let mut got: Vec<String> = keys
                        .iter()
                        .map(|k| show(Some(&Value::from(k.as_str()))))
                        .collect();
                    let mut want: Vec<String> =
                        want_items.iter().map(|item| show(Some(item))).collect();
                    got.sort();
                    want.sort();
                    got == want
                }
            }
            _ => false,
        };
        if !ok {
            ctx.err(
                &format!("case {name}.last_outage"),
                format!(
                    "expected exactly {}, got {}",
                    join_values(want_raw, ", "),
                    keys.join(", ")
                ),
            );
        }
    }
}

pub(super) fn r19_case_outage_away(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let console_gap = get(Some(case), "console_gap_ms");
        let channel_gap = get(Some(case), "channel_gap_ms");
        let expected = if is_integer(console_gap) {
            match (num(console_gap), num(channel_gap)) {
                (Some(a), Some(b)) => a.min(b),
                _ => f64::NAN,
            }
        } else {
            num_or_nan(channel_gap)
        };
        let away = outage.get("away_ms");
        if !is_u64(away) || num(away) != Some(expected) {
            ctx.err(
                &format!("case {name}.last_outage.away_ms"),
                format!(
                    "expected {} ms (the winning gap), got {}",
                    format_js_number(expected),
                    show(away)
                ),
            );
        }
    }
}

pub(super) fn r20_case_outage_back_at(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let back = outage.get("back_at_ms");
        let path = format!("case {name}.last_outage.back_at_ms");
        if matches!(back, Some(Value::String(_))) {
            ctx.err(
                &path,
                format!(
                    "expected a u64 epoch-ms number, NEVER an ISO string; got {}",
                    show(back)
                ),
            );
        } else if !is_u64(back) {
            ctx.err(
                &path,
                format!("expected a u64 epoch-ms integer, got {}", show(back)),
            );
        }
    }
}

pub(super) fn r21_case_outage_source(ctx: &mut Ctx) {
    let allowed = ctx.sub("wire", "source_values");
    let joined = join_values(allowed, " | ");
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let source = outage.get("source");
        if !array_contains(allowed, source) {
            ctx.err(
                &format!("case {name}.last_outage.source"),
                format!("expected one of {joined}, got {}", show(source)),
            );
        }
    }
}

pub(super) fn r22_case_both_sources(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        if !is_integer(get(Some(case), "console_gap_ms")) {
            continue;
        }
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let source = outage.get("source");
        if !is_str(source, "console") {
            ctx.err(
                &format!("case {name}.last_outage.source"),
                format!(
                    "console pair wins over the device gap (wire.precedence), got {}",
                    show(source)
                ),
            );
        }
    }
}

pub(super) fn r23_case_web_types(ctx: &mut Ctx) {
    let allowed = ctx.sub("wire", "source_values");
    let joined = join_values(allowed, " | ");
    for (name, case) in case_entries(ctx) {
        let case_opt = Some(case);
        if has_own(case_opt, "web_text") {
            let web_text = get(case_opt, "web_text");
            let ok = matches!(web_text, Some(Value::Null))
                || matches!(web_text, Some(Value::String(s)) if !s.is_empty());
            if !ok {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected null or a non-empty string, got {}",
                        show(web_text)
                    ),
                );
            }
        }
        if has_own(case_opt, "web_attribute") {
            let web_attribute = get(case_opt, "web_attribute");
            if !matches!(web_attribute, Some(Value::Null))
                && !array_contains(allowed, web_attribute)
            {
                ctx.err(
                    &format!("case {name}.web_attribute"),
                    format!(
                        "expected null or one of {joined}, got {}",
                        show(web_attribute)
                    ),
                );
            }
        }
        if matches!(get(case_opt, "console_accepts"), Some(Value::Bool(false)))
            && has_own(case_opt, "web_text")
        {
            let web_text = get(case_opt, "web_text");
            if !matches!(web_text, Some(Value::Null)) {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!("a rejected gap must draw no line, got {}", show(web_text)),
                );
            }
        }
    }
}

pub(super) fn r24_case_web_floor(ctx: &mut Ctx) {
    let floor_raw = ctx.sub("constants", "recovery_floor_ms");
    let floor_num = num(floor_raw);
    for (name, case) in case_entries(ctx) {
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        if !has_own(Some(case), "web_text") {
            continue;
        }
        let web_text = get(Some(case), "web_text");
        if let (Some(away), Some(floor)) = (num(outage.get("away_ms")), floor_num) {
            if away < floor && !matches!(web_text, Some(Value::Null)) {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected null below the {} ms web floor, got {}",
                        raw(floor_raw),
                        show(web_text)
                    ),
                );
            }
            if away >= floor
                && matches!(web_text, Some(Value::Null))
                && !js_truthy(get(Some(case), "restart_inside_gap"))
            {
                ctx.err(
                    &format!("case {name}.web_text"),
                    format!(
                        "expected a non-null line at or above the {} ms floor, got null",
                        raw(floor_raw)
                    ),
                );
            }
        }
    }
}

pub(super) fn r25_case_restart(ctx: &mut Ctx) {
    for (name, case) in case_entries(ctx) {
        if name.as_str() != "restart_inside_gap" && !has_own(Some(case), "duration_shown") {
            continue;
        }
        let path = format!("case {name}");
        if !matches!(get(Some(case), "duration_shown"), Some(Value::Bool(false))) {
            ctx.err(
                &format!("{path}.duration_shown"),
                "a console restart inside the gap must withhold the duration (duration_shown: false)"
                    .to_owned(),
            );
        }
        let web_text = get(Some(case), "web_text");
        let sentence_ok = matches!(web_text, Some(Value::String(s)) if !s.is_empty() && !s.contains("back after"));
        if !sentence_ok {
            ctx.err(
                &format!("{path}.web_text"),
                "restart must still draw a sentence with no duration (no \"back after\")"
                    .to_owned(),
            );
        }
        let Some(Value::Object(outage)) = get(Some(case), "last_outage") else {
            continue;
        };
        let (Some(back), Some(away)) = (num(outage.get("back_at_ms")), num(outage.get("away_ms")))
        else {
            continue;
        };
        let begin = back - away;
        let restarted = get(Some(case), "console_restarted_at_ms");
        let inside =
            is_integer(restarted) && num(restarted).is_some_and(|r| r > begin && r <= back);
        if !inside {
            ctx.err(
                &format!("{path}.console_restarted_at_ms"),
                format!(
                    "must lie in ({}, {}] (restart inside the gap), got {}",
                    format_js_number(begin),
                    format_js_number(back),
                    show(restarted)
                ),
            );
        }
    }
}
