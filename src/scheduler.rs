use crate::config::{ScheduleConfig, ScheduleMode};
use crate::engine::AppCore;
use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveTime, TimeZone, Utc};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

#[derive(Default)]
struct SignalState {
    woken: bool,
    rotate_requested: bool,
    shutdown: bool,
}

#[derive(Clone)]
pub struct SchedulerHandle {
    signal: Arc<(Mutex<SignalState>, Condvar)>,
}

impl SchedulerHandle {
    pub fn new() -> Self {
        Self {
            signal: Arc::new((Mutex::new(SignalState::default()), Condvar::new())),
        }
    }

    pub fn wake(&self) {
        let (lock, cvar) = &*self.signal;
        let mut st = lock.lock().unwrap();
        st.woken = true;
        cvar.notify_all();
    }

    pub fn request_rotate(&self) {
        let (lock, cvar) = &*self.signal;
        let mut st = lock.lock().unwrap();
        st.rotate_requested = true;
        st.woken = true;
        cvar.notify_all();
    }

    pub fn shutdown(&self) {
        let (lock, cvar) = &*self.signal;
        let mut st = lock.lock().unwrap();
        st.shutdown = true;
        st.woken = true;
        cvar.notify_all();
    }
}

pub fn spawn_scheduler(core: Arc<AppCore>, handle: SchedulerHandle, is_startup_launch: bool) {
    thread::Builder::new()
        .name("wallper-scheduler".to_string())
        .spawn(move || {
            let cfg = core.config_snapshot();
            if is_startup_launch && cfg.schedule.change_on_startup && !cfg.behavior.paused {
                crate::log_info!("Triggering startup wallpaper rotation");
                let _ = core.rotate_now();
            }

            loop {
                // 1. Check any pending delayed auto-saves and saved-folder retention (respecting cooldown)
                let next_autosave = core.process_pending_autosave();
                let next_prune = core.prune_saved_folder();

                // 2. Check if rotation is requested or due now
                let manual_rotate = {
                    let (lock, _) = &*handle.signal;
                    let mut st = lock.lock().unwrap();
                    if st.shutdown {
                        break;
                    }
                    let req = st.rotate_requested;
                    st.rotate_requested = false;
                    st.woken = false;
                    req
                };

                let cfg = core.config_snapshot();
                let last_changed = core.state_snapshot().last_changed_at;
                let next_rot = next_rotation_delay(
                    &cfg.schedule,
                    last_changed,
                    Utc::now(),
                    cfg.behavior.paused,
                );

                if manual_rotate || next_rot == Some(Duration::ZERO) {
                    let _ = core.rotate_now();
                    // Re-evaluate immediately so autosave timer & next interval are fresh
                    continue;
                }

                // 3. Sleep efficiently until the soonest event (rotation, autosave, or retention cooldown)
                let sleep_for = [next_rot, next_autosave, next_prune]
                    .into_iter()
                    .flatten()
                    .min();

                let (lock, cvar) = &*handle.signal;
                let st = lock.lock().unwrap();
                if st.shutdown {
                    break;
                }
                if st.woken || st.rotate_requested {
                    continue;
                }

                match sleep_for {
                    Some(dur) => {
                        // Cap single sleep at 15 min so DST transitions or clock jumps stay accurate
                        let capped = dur.min(Duration::from_secs(15 * 60)).max(Duration::from_secs(1));
                        drop(cvar.wait_timeout(st, capped).unwrap());
                    }
                    None => {
                        drop(cvar.wait(st).unwrap());
                    }
                }
            }
            crate::log_info!("Scheduler thread exited");
        })
        .expect("Failed to spawn scheduler thread");
}

pub fn next_rotation_delay(
    schedule: &ScheduleConfig,
    last_changed: Option<DateTime<Utc>>,
    now_utc: DateTime<Utc>,
    paused: bool,
) -> Option<Duration> {
    if paused {
        return None;
    }

    match schedule.mode {
        ScheduleMode::Manual => None,
        ScheduleMode::EveryMinutes => {
            let interval = ChronoDuration::minutes(schedule.minutes.max(1) as i64);
            Some(interval_delay(last_changed, now_utc, interval))
        }
        ScheduleMode::EveryHours => {
            let interval = ChronoDuration::hours(schedule.hours.max(1) as i64);
            Some(interval_delay(last_changed, now_utc, interval))
        }
        ScheduleMode::DailyAt => {
            let now_local = now_utc.with_timezone(&Local);
            let last_local = last_changed.map(|t| t.with_timezone(&Local));
            Some(daily_delay(
                schedule.daily_hour,
                schedule.daily_minute,
                last_local,
                now_local,
            ))
        }
    }
}

fn interval_delay(
    last_changed: Option<DateTime<Utc>>,
    now_utc: DateTime<Utc>,
    interval: ChronoDuration,
) -> Duration {
    let Some(last) = last_changed else {
        return interval
            .to_std()
            .unwrap_or_else(|_| Duration::from_secs(3600));
    };
    let due = last + interval;
    let rem = due.signed_duration_since(now_utc);
    if rem.num_seconds() <= 0 {
        Duration::ZERO
    } else {
        rem.to_std().unwrap_or(Duration::ZERO)
    }
}

fn daily_delay<Tz: TimeZone>(
    hour: u8,
    minute: u8,
    last_changed: Option<DateTime<Tz>>,
    now: DateTime<Tz>,
) -> Duration {
    let target_time =
        NaiveTime::from_hms_opt(hour.min(23) as u32, minute.min(59) as u32, 0).unwrap();
    let today_naive = now.date_naive().and_time(target_time);
    let today_target = now
        .timezone()
        .from_local_datetime(&today_naive)
        .earliest()
        .unwrap_or_else(|| now.clone());

    if now >= today_target {
        // Missed today's scheduled change (e.g. PC was asleep at 08:00)? Catch up now!
        if let Some(last) = last_changed {
            if last < today_target {
                return Duration::ZERO;
            }
        }
        let tomorrow_naive = (now.date_naive() + ChronoDuration::days(1)).and_time(target_time);
        let tomorrow_target = now
            .timezone()
            .from_local_datetime(&tomorrow_naive)
            .earliest()
            .unwrap_or_else(|| now.clone() + ChronoDuration::hours(24));
        let rem = tomorrow_target.signed_duration_since(now);
        rem.to_std().unwrap_or_else(|_| Duration::from_secs(60))
    } else {
        let rem = today_target.signed_duration_since(now);
        rem.to_std().unwrap_or(Duration::ZERO)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn interval_triggers_immediately_when_overdue() {
        let mut sched = ScheduleConfig::default();
        sched.mode = ScheduleMode::EveryMinutes;
        sched.minutes = 30;

        let now = Utc::now();
        let last = now - ChronoDuration::minutes(45);
        assert_eq!(
            next_rotation_delay(&sched, Some(last), now, false),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn interval_waits_remaining_time() {
        let mut sched = ScheduleConfig::default();
        sched.mode = ScheduleMode::EveryHours;
        sched.hours = 2;

        let now = Utc::now();
        let last = now - ChronoDuration::minutes(30);
        let delay = next_rotation_delay(&sched, Some(last), now, false).unwrap();
        assert_eq!(delay.as_secs(), 90 * 60);
    }

    #[test]
    fn daily_catches_up_after_sleep() {
        let tz = FixedOffset::east_opt(3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
        let yesterday = tz.with_ymd_and_hms(2026, 6, 14, 8, 0, 0).unwrap();
        // Scheduled for 08:00, now is 10:30, last changed yesterday -> immediate catch-up
        assert_eq!(daily_delay(8, 0, Some(yesterday), now), Duration::ZERO);
    }

    #[test]
    fn daily_waits_for_tomorrow_if_already_changed_today() {
        let tz = FixedOffset::east_opt(3600).unwrap();
        let now = tz.with_ymd_and_hms(2026, 6, 15, 10, 30, 0).unwrap();
        let this_morning = tz.with_ymd_and_hms(2026, 6, 15, 8, 1, 0).unwrap();
        let wait = daily_delay(8, 0, Some(this_morning), now);
        // 21h 30m until 08:00 tomorrow
        assert_eq!(wait.as_secs(), (21 * 60 + 30) * 60);
    }

    #[test]
    fn paused_returns_none() {
        let sched = ScheduleConfig::default();
        assert_eq!(next_rotation_delay(&sched, None, Utc::now(), true), None);
    }
}
