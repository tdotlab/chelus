---
name: scheduled-jobs
description: Use when setting up a reminder or a recurring check.
version: 0.1.0
author: Chelus
---

# Scheduled Jobs

Jobs that run at a set time and message the owner. Chelus has its own scheduler: use the
`cron` tool, not the system's cron or Android's job scheduler.

## When to Use

- "Remind me", "every morning", "tell me if", "check this once a week".
- A job needs other words, another time, or has to stop.

## Procedure

1. `cron` with `list` first. If a job covers this already, `update` it.
2. Settle what decides the job: when, what exactly to look at, and whether a good result
   should be silent. Ask only what the owner hasn't said.
3. Write the prompt as a complete order. Each run is a fresh conversation that knows
   nothing of this one and can't ask. Name the tool to use, the limit that matters and the
   shape of the message: "Use battery_status. If it is under 30 percent, say so in one line."
4. For "only tell me if", end with: otherwise reply exactly [SILENT]. That is the only
   word that sends nothing; anything else reaches the owner as a message.
5. Pick the rarest schedule that does it. Forms that work: `in 30m`, `every 2h`,
   `every day at 9am`, `every monday 9am`, `2027-01-02T09:00`, or five cron fields.
6. For a check that needs no thinking, a `.sh` or `.py` script with `no_agent` costs no
   tokens: what it prints is the message, and printing nothing sends nothing. The owner puts it in
   Chelus's `scripts` folder; `chelus status` shows where the data folder is.
7. Tell the owner the job's name and its first run, in local time. Offer to try it once
   with `run`.

## Pitfalls

- In Termux and on Linux, jobs run only while the Telegram bridge runs and the device is awake. The
  Android app wakes the phone for them, though a phone's battery saver can still make them late.
  Say this whenever the timing matters. An alarm clock is the right tool for waking up.
- Nobody is there to approve anything. A job that needs the shell or writes files works
  only if the owner gave that exact action "Always" beforehand. Prefer tools that don't ask.
- A job can't change memory or make more jobs.
- One failed read is not a finding. Tell the job to try once more before it reports trouble.
- A quiet test run proves only that silence works. Test the case that speaks, too.
- Late runs happen when the device was asleep or off; the message says so.

## Verification

`cron` `list` shows the job with the schedule you told the owner, and a `run` gave the
message they asked for.
