use serde_json::Value;

use crate::approval::{ApprovalRequest, Choice, CHOICES_ONCE_DENY};
use crate::config::Settings;
use crate::cron::{self, bad_sentinel, scan};
use crate::schedule;
use crate::store::now_secs;
use crate::tools::{ToolCtx, ToolError};

/// Audit fix: `pause` is also gated (prevents silent disabling of monitoring jobs).
const GATED: &[&str] = &["create", "update", "pause", "resume", "remove", "run"];

pub fn handle(s: &Settings, args: &Value, ctx: &mut ToolCtx<'_>) -> Result<String, ToolError> {
    if ctx.guest {
        return Err(ToolError("cron is for the owner only".to_string()));
    }
    if ctx.actor != "foreground" {
        return Err(ToolError("cron tool is only available in foreground chat".to_string()));
    }
    let action = args
        .get("action")
        .and_then(Value::as_str)
        .ok_or_else(|| ToolError("action is required".to_string()))?;

    if action == "list" {
        let jobs = ctx.store.cron_jobs();
        if jobs.is_empty() {
            return Ok("No scheduled jobs.".to_string());
        }
        return Ok(jobs
            .iter()
            .map(cron::describe_job)
            .collect::<Vec<_>>()
            .join("\n\n"));
    }

    // Audit fix: validate EVERYTHING before asking the owner for approval!
    let mut detail_lines = Vec::new();
    let title = match action {
        "create" => {
            let sched_raw = args
                .get("schedule")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError("create requires schedule".to_string()))?;
            let no_agent = args.get("no_agent").and_then(Value::as_bool).unwrap_or(false);
            let script = args.get("script").and_then(Value::as_str).filter(|x| !x.trim().is_empty());
            let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("").trim();
            if no_agent && script.is_none() {
                return Err(ToolError("no_agent=true requires script".to_string()));
            }
            if let Some(sc) = script {
                cron::resolve_script_path(s, sc).map_err(|e| ToolError(e.0))?;
            }
            if !no_agent && prompt.is_empty() {
                return Err(ToolError("create requires prompt (unless no_agent=true)".to_string()));
            }
            if !prompt.is_empty() {
                scan::scan(prompt).map_err(ToolError)?;
                if let Some(msg) = bad_sentinel(prompt) {
                    return Err(ToolError(msg));
                }
            }
            let now = now_secs();
            let parsed = schedule::parse(sched_raw, now).map_err(|e| ToolError(e.0))?;
            if !schedule::is_recurring(&parsed) {
                let run_at = parsed.get("run_at").and_then(Value::as_f64).unwrap_or(now);
                if run_at < now - 60.0 {
                    return Err(ToolError("one-shot schedule is in the past".to_string()));
                }
            }
            detail_lines.push(format!("Schedule: {sched_raw}"));
            if let Some(n) = args.get("name").and_then(Value::as_str) {
                detail_lines.push(format!("Name: {n}"));
            }
            if let Some(sc) = script {
                detail_lines.push(format!(
                    "Script: {sc}{}",
                    if no_agent { " (no-agent)" } else { "" }
                ));
            }
            if !prompt.is_empty() {
                detail_lines.push(format!("Prompt:\n{prompt}"));
            }
            "Schedule a new job"
        }
        "update" | "pause" | "resume" | "remove" | "run" => {
            let ref_id = args
                .get("job_id")
                .and_then(Value::as_str)
                .ok_or_else(|| ToolError(format!("{action} requires job_id")))?;
            let job = cron::resolve(ctx.store, ref_id).map_err(|e| ToolError(e.0))?;
            detail_lines.push(format!("Job: {} ({})", job.name, job.id));
            if action == "update" {
                if job.state == "completed" {
                    return Err(ToolError("cannot update a completed job".to_string()));
                }
                let mut any_change = false;
                if let Some(sr) = args.get("schedule").and_then(Value::as_str) {
                    let parsed = schedule::parse(sr, now_secs()).map_err(|e| ToolError(e.0))?;
                    if !schedule::is_recurring(&parsed)
                        && parsed.get("run_at").and_then(Value::as_f64).unwrap_or(0.0) < now_secs() - 60.0
                    {
                        return Err(ToolError("one-shot schedule is in the past".to_string()));
                    }
                    detail_lines.push(format!("New schedule: {sr}"));
                    any_change = true;
                }
                if let Some(p) = args.get("prompt").and_then(Value::as_str) {
                    if !p.trim().is_empty() {
                        scan::scan(p).map_err(ToolError)?;
                        if let Some(msg) = bad_sentinel(p) {
                            return Err(ToolError(msg));
                        }
                    }
                    detail_lines.push(format!(
                        "New prompt: {}",
                        if p.trim().is_empty() { "(cleared)" } else { p }
                    ));
                    any_change = true;
                }
                if let Some(sc) = args.get("script").and_then(Value::as_str) {
                    if !sc.trim().is_empty() {
                        cron::resolve_script_path(s, sc).map_err(|e| ToolError(e.0))?;
                    }
                    detail_lines.push(format!(
                        "New script: {}",
                        if sc.trim().is_empty() { "(removed)" } else { sc }
                    ));
                    any_change = true;
                }
                if let Some(n) = args.get("name").and_then(Value::as_str) {
                    detail_lines.push(format!("New name: {n}"));
                    any_change = true;
                }
                if let Some(r) = args.get("repeat").and_then(Value::as_i64) {
                    detail_lines.push(format!("New repeat: {r}"));
                    any_change = true;
                }
                if let Some(c) = args.get("catch_up").and_then(Value::as_bool) {
                    detail_lines.push(format!("New catch_up: {c}"));
                    any_change = true;
                }
                if !any_change {
                    return Err(ToolError("update did not specify any fields to change".to_string()));
                }
            } else {
                if !job.prompt.is_empty() {
                    detail_lines.push(format!("Prompt: {}", job.prompt));
                }
                match action {
                    "pause" if job.state != "scheduled" => {
                        return Err(ToolError(format!("job is {} (not scheduled)", job.state)));
                    }
                    "resume" if !matches!(job.state.as_str(), "paused" | "error") => {
                        return Err(ToolError(format!("job is {} (not paused/error)", job.state)));
                    }
                    "run" if job.state != "scheduled" => {
                        return Err(ToolError(format!("job is {} (resume it first)", job.state)));
                    }
                    _ => {}
                }
            }
            match action {
                "update" => "Change a scheduled job",
                "pause" => "Pause a scheduled job",
                "resume" => "Resume a scheduled job",
                "remove" => "Delete a scheduled job",
                _ => "Run a scheduled job now",
            }
        }
        _ => return Err(ToolError(format!("unknown cron action '{action}'"))),
    };

    if GATED.contains(&action) {
        let purpose = args.get("purpose").and_then(Value::as_str).unwrap_or("");
        let req = ApprovalRequest::new(
            format!("cron {action}"),
            title,
            purpose,
            detail_lines.join("\n"),
            CHOICES_ONCE_DENY,
            None,
        );
        // Fail-closed: only exact Choice::Once proceeds.
        if req.clone().validate_choice((ctx.approve)(req)) != Choice::Once {
            return Ok("denied: the owner did not approve this scheduled job change".to_string());
        }
    }

    match action {
        "create" => {
            let job = cron::create(
                s,
                ctx.store,
                args.get("schedule").and_then(Value::as_str).unwrap_or(""),
                args.get("prompt").and_then(Value::as_str).unwrap_or(""),
                args.get("name").and_then(Value::as_str),
                args.get("repeat").and_then(Value::as_i64),
                args.get("catch_up").and_then(Value::as_bool).unwrap_or(true),
                args.get("script").and_then(Value::as_str),
                args.get("no_agent").and_then(Value::as_bool).unwrap_or(false),
            )
            .map_err(|e| ToolError(e.0))?;
            Ok(format!(
                "Created:\n{}\n\nNote: jobs run while the Telegram bridge is running, in a fresh conversation without chat history. Risky actions need an 'Always' grant.",
                cron::describe_job(&job)
            ))
        }
        "update" => {
            let ref_id = args.get("job_id").and_then(Value::as_str).unwrap_or("");
            let mut job = cron::resolve(ctx.store, ref_id).map_err(|e| ToolError(e.0))?;
            if let Some(sr) = args.get("schedule").and_then(Value::as_str) {
                let parsed = schedule::parse(sr, now_secs()).map_err(|e| ToolError(e.0))?;
                let nxt = schedule::next_run(&parsed, now_secs());
                job.schedule = parsed;
                job.next_run_at = nxt;
                job.regular_next_run_at = nxt;
                if job.state == "error" {
                    job.state = "scheduled".to_string();
                }
            }
            if let Some(p) = args.get("prompt").and_then(Value::as_str) {
                job.prompt = p.trim().to_string();
            }
            if let Some(sc) = args.get("script").and_then(Value::as_str) {
                job.script = if sc.trim().is_empty() {
                    None
                } else {
                    Some(sc.trim().to_string())
                };
            }
            if let Some(na) = args.get("no_agent").and_then(Value::as_bool) {
                job.no_agent = na;
            }
            if job.no_agent && job.script.is_none() {
                return Err(ToolError("no_agent=true requires a script".to_string()));
            }
            if !job.no_agent && job.prompt.is_empty() {
                return Err(ToolError("prompt must not be empty unless no_agent=true".to_string()));
            }
            if let Some(n) = args.get("name").and_then(Value::as_str) {
                if !n.trim().is_empty() {
                    job.name = n.trim().chars().take(cron::NAME_CHARS).collect();
                }
            }
            if let Some(r) = args.get("repeat").and_then(Value::as_i64) {
                job.repeat_times = if r > 0 { Some(r) } else { None };
            }
            if let Some(c) = args.get("catch_up").and_then(Value::as_bool) {
                job.catch_up = c;
            }
            job.retries = 0;
            ctx.store.cron_save(&job).map_err(|e| ToolError(e.to_string()))?;
            Ok(format!("Updated:\n{}", cron::describe_job(&job)))
        }
        "pause" => {
            let job = cron::pause(ctx.store, args.get("job_id").and_then(Value::as_str).unwrap_or(""))
                .map_err(|e| ToolError(e.0))?;
            Ok(format!("Paused:\n{}", cron::describe_job(&job)))
        }
        "resume" => {
            let job = cron::resume(ctx.store, args.get("job_id").and_then(Value::as_str).unwrap_or(""))
                .map_err(|e| ToolError(e.0))?;
            Ok(format!("Resumed:\n{}", cron::describe_job(&job)))
        }
        "remove" => {
            let job = cron::remove(ctx.store, args.get("job_id").and_then(Value::as_str).unwrap_or(""))
                .map_err(|e| ToolError(e.0))?;
            Ok(format!("Removed job {} ({}).", job.id, job.name))
        }
        "run" => {
            let job = cron::trigger(ctx.store, args.get("job_id").and_then(Value::as_str).unwrap_or(""))
                .map_err(|e| ToolError(e.0))?;
            Ok(format!("Queued {} ({}) to run on the bridge's next tick; its result comes as a separate message.", job.name, job.id))
        }
        _ => unreachable!(),
    }
}
