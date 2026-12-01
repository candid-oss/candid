//! Cold-start phase and calendar window rules. The store supplies the settled state of each pass.

use crate::Clock;
use chrono::Days;
use serde::Serialize;
use std::ops::Range;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Pass {
    Pending,
    /// Includes recoverable waits. Permanent gaps may be settled.
    Processing,
    Settled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ColdStartState {
    NotStarted,
    ProcessingRecent,
    Preliminary,
    Backfilling,
    Complete,
}

/// Has a grounded result refers to the recent pass, independently of the phase returned here.
pub fn state(recent: Pass, older: Pass, has_grounded_result: bool) -> ColdStartState {
    match (recent, older) {
        (Pass::Pending, _) => ColdStartState::NotStarted,
        (Pass::Processing, _) => ColdStartState::ProcessingRecent,
        (Pass::Settled, Pass::Settled) => ColdStartState::Complete,
        (Pass::Settled, Pass::Pending) if has_grounded_result => ColdStartState::Preliminary,
        (Pass::Settled, _) => ColdStartState::Backfilling,
    }
}

/// The most recent 14 local calendar days, including today, as a half-open range of UTC
/// milliseconds. Calendar arithmetic preserves the intended window on a daylight saving change.
pub fn recent_window(clock: &Clock) -> Range<i64> {
    let today = clock.zone.local(clock.now_ms()).date();
    let start = today.checked_sub_days(Days::new(13)).unwrap_or(today);
    let end = today.succ_opt().unwrap_or(today);
    clock.zone.day_start(start)..clock.zone.day_start(end)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Zone;

    #[test]
    fn recoverable_waits_and_empty_recent_pass_do_not_claim_preliminary_or_complete() {
        use ColdStartState::*;
        use Pass::*;

        assert_eq!(state(Pending, Pending, false), NotStarted);
        assert_eq!(state(Processing, Pending, true), ProcessingRecent);
        assert_eq!(state(Settled, Pending, true), Preliminary);
        assert_eq!(state(Settled, Pending, false), Backfilling);
        assert_eq!(state(Settled, Processing, false), Backfilling);
        assert_eq!(state(Settled, Settled, false), Complete);
    }

    #[test]
    fn recent_window_covers_fourteen_local_dates_across_a_clock_change() {
        let zone = Zone::named("America/New_York").unwrap();
        let now = Clock::default()
            .parse("2026-03-10T12:00:00Z", false)
            .unwrap();
        let clock = Clock::fixed(now, zone);
        let window = recent_window(&clock);
        assert_eq!(clock.iso(window.start), "2026-02-25T00:00:00.000-05:00");
        assert_eq!(clock.iso(window.end), "2026-03-11T00:00:00.000-04:00");
        assert_eq!(window.end - window.start, (14 * 24 - 1) * 3_600_000);
    }
}
