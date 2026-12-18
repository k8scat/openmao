use anyhow::{bail, Result};
use chrono::{Datelike, Local, NaiveDateTime, NaiveTime, TimeZone};
use openmao_protocol::model::RoutineSchedule;
use std::path::Path;
use std::process::Command;

/// Parses human interval strings (`45s`, `30m`, `2h`, `1h30m`, or bare minutes `15`).
pub fn parse_interval_seconds(spec: &str) -> Result<u64> {
    let s = spec.trim();
    if s.is_empty() {
        bail!("interval cannot be empty");
    }
    if let Ok(mins) = s.parse::<u64>() {
        if mins == 0 {
            bail!("interval must be > 0");
        }
        return Ok(mins * 60);
    }
    let mut total: u64 = 0;
    let mut num_buf = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num_buf.push(ch);
        } else {
            let n: u64 = num_buf
                .parse()
                .map_err(|_| anyhow::anyhow!("invalid interval `{spec}`"))?;
            num_buf.clear();
            match ch.to_ascii_lowercase() {
                's' => total = total.saturating_add(n),
                'm' => total = total.saturating_add(n * 60),
                'h' => total = total.saturating_add(n * 3600),
                'd' => total = total.saturating_add(n * 86400),
                _ => bail!("unknown unit `{ch}` in interval `{spec}`"),
            }
        }
    }
    if !num_buf.is_empty() {
        let mins: u64 = num_buf.parse()?;
        total = total.saturating_add(mins * 60);
    }
    if total == 0 {
        bail!("interval must be > 0");
    }
    Ok(total)
}

pub fn compute_next_fire_timestamp(schedule: &RoutineSchedule, now_ts: i64) -> Option<i64> {
    match schedule {
        RoutineSchedule::Every { seconds, .. } => Some(now_ts + (*seconds as i64)),
        RoutineSchedule::Daily { hhmm } => {
            let t = NaiveTime::parse_from_str(hhmm, "%H:%M").ok()?;
            let now = Local.timestamp_opt(now_ts, 0).single()?;
            let today_dt = now.date_naive().and_time(t);
            let candidate = Local.from_local_datetime(&today_dt).single()?;
            if candidate.timestamp() > now_ts {
                Some(candidate.timestamp())
            } else {
                let tomorrow = (now.date_naive() + chrono::Duration::days(1)).and_time(t);
                Local
                    .from_local_datetime(&tomorrow)
                    .single()
                    .map(|dt| dt.timestamp())
            }
        }
        RoutineSchedule::Weekly { days, hhmm } => {
            let t = NaiveTime::parse_from_str(hhmm, "%H:%M").ok()?;
            let now = Local.timestamp_opt(now_ts, 0).single()?;
            let wanted: Vec<chrono::Weekday> = days
                .iter()
                .filter_map(|d| match d.trim().to_ascii_lowercase().as_str() {
                    "mon" => Some(chrono::Weekday::Mon),
                    "tue" => Some(chrono::Weekday::Tue),
                    "wed" => Some(chrono::Weekday::Wed),
                    "thu" => Some(chrono::Weekday::Thu),
                    "fri" => Some(chrono::Weekday::Fri),
                    "sat" => Some(chrono::Weekday::Sat),
                    "sun" => Some(chrono::Weekday::Sun),
                    _ => None,
                })
                .collect();
            if wanted.is_empty() {
                return None;
            }
            for offset in 0..8 {
                let d = now.date_naive() + chrono::Duration::days(offset);
                if wanted.contains(&d.weekday()) {
                    let dt = Local.from_local_datetime(&d.and_time(t)).single()?;
                    if dt.timestamp() > now_ts {
                        return Some(dt.timestamp());
                    }
                }
            }
            None
        }
        RoutineSchedule::Once { datetime } => {
            let ndt = NaiveDateTime::parse_from_str(datetime, "%Y-%m-%d %H:%M").ok()?;
            let dt = Local.from_local_datetime(&ndt).single()?;
            if dt.timestamp() >= now_ts {
                Some(dt.timestamp())
            } else {
                None
            }
        }
        RoutineSchedule::GitHub { .. } => Some(now_ts + 120), // Polled every 2 minutes
    }
}

pub fn run_pre_run_script(
    script: &str,
    project_dir: &Path,
    workspace_name: &str,
    routine_name: &str,
    terminal_name: &str,
) -> Result<String> {
    let out = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .current_dir(project_dir)
        .env("MAO_WORKSPACE_NAME", workspace_name)
        .env("MAO_WORKSPACE_DIR", project_dir)
        .env("MAO_ROUTINE_NAME", routine_name)
        .env("MAO_TERMINAL_NAME", terminal_name)
        .output()?;
    if !out.status.success() {
        bail!("pre-run script exited with {}", out.status);
    }
    let mut stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if stdout.len() > 65536 {
        stdout.truncate(65536);
    }
    Ok(stdout.trim_end().to_string())
}
