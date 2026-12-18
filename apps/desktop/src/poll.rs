//! Coalesced, visibility-aware run summary polling (bridge contract 4.5).
//!
//! The schedule is a pure state machine: every method takes the current time, so tests drive it
//! with their own clock. The bridge owns the requests and the emission.

use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::Value;

pub const FOCUSED_CADENCE: Duration = Duration::from_secs(5);
pub const UNFOCUSED_CADENCE: Duration = Duration::from_secs(15);
pub const MIN_BACKOFF: Duration = Duration::from_secs(5);
pub const MAX_BACKOFF: Duration = Duration::from_secs(60);
/// Summary requests in flight at once, across every query and generation.
pub const MAX_IN_FLIGHT: usize = 2;

/// A screen area that the renderer reports as visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    InboxBadge,
    HomeNeedsYou,
    HomeRunning,
    HomeRecent,
    History,
}

/// One first-page summary query. Surfaces that show the same rows share it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Query {
    Inbox,
    Running,
    Recent,
    History,
}

/// Priority order when the in-flight limit leaves room for fewer queries than are due.
pub const QUERIES: [Query; 4] = [Query::Inbox, Query::Running, Query::Recent, Query::History];

impl Query {
    pub fn name(self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Running => "running",
            Self::Recent => "recent",
            Self::History => "history",
        }
    }

    /// The `GET /v1/run-summaries` query string.
    pub fn query_string(self) -> &'static str {
        match self {
            Self::Inbox => "pending_decisions=true&limit=20",
            Self::Running => "state=queued,running,verifying&limit=20",
            Self::Recent => "terminal_only=true&limit=5",
            Self::History => "",
        }
    }

    fn of(surface: Surface) -> Self {
        match surface {
            Surface::InboxBadge | Surface::HomeNeedsYou => Self::Inbox,
            Surface::HomeRunning => Self::Running,
            Surface::HomeRecent => Self::Recent,
            Surface::History => Self::History,
        }
    }

    /// History refreshes on entry, focus and explicit Refresh only.
    fn timed(self) -> bool {
        self != Self::History
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Why a summary request failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// The attachment failed: every query waits for a new generation.
    Attach,
    /// Any other error: this query backs off.
    Other,
}

#[derive(Debug, Default)]
struct Slot {
    visible: bool,
    pending: bool,
    /// Generation of the request in flight.
    in_flight: Option<u64>,
    follow_up: bool,
    last_done: Option<Instant>,
    backoff: Option<Duration>,
    not_before: Option<Instant>,
    last_emitted: Option<Value>,
}

#[derive(Debug)]
pub struct Scheduler {
    slots: [Slot; 4],
    surfaces: Vec<Surface>,
    renderer_visible: bool,
    minimized: bool,
    focused: bool,
    paused: bool,
    g: u64,
}

impl Scheduler {
    /// A shown, focused window with no visible surface yet.
    pub fn new(g: u64) -> Self {
        Self {
            slots: Default::default(),
            surfaces: Vec::new(),
            renderer_visible: true,
            minimized: false,
            focused: true,
            paused: false,
            g,
        }
    }

    /// The renderer is visible and the native window is not minimized.
    pub fn shown(&self) -> bool {
        self.renderer_visible && !self.minimized
    }

    pub fn focused(&self) -> bool {
        self.focused
    }

    pub fn paused(&self) -> bool {
        self.paused
    }

    fn cadence(&self) -> Duration {
        if self.focused {
            FOCUSED_CADENCE
        } else {
            UNFOCUSED_CADENCE
        }
    }

    /// Apply the renderer report. A query that becomes visible refreshes at once, and `refresh`
    /// refreshes every visible query.
    pub fn set_surfaces(&mut self, surfaces: &[Surface], renderer_visible: bool, refresh: bool) {
        self.surfaces = surfaces.to_vec();
        self.renderer_visible = renderer_visible;
        self.update_visibility(refresh);
    }

    /// Native focus. Gaining it refreshes every visible query, History included.
    pub fn set_focused(&mut self, focused: bool) {
        let gained = focused && !self.focused;
        self.focused = focused;
        if gained {
            self.trigger_visible(|_| true);
        }
    }

    pub fn set_minimized(&mut self, minimized: bool) {
        self.minimized = minimized;
        self.update_visibility(false);
    }

    /// A settled intent, Stop, decision or revoke.
    pub fn mutation_acknowledged(&mut self) {
        self.trigger_visible(Query::timed);
    }

    /// A new attach generation resumes polling and refreshes at once.
    pub fn new_generation(&mut self, g: u64) {
        self.g = g;
        self.paused = false;
        for slot in &mut self.slots {
            slot.backoff = None;
            slot.not_before = None;
        }
        self.trigger_visible(Query::timed);
    }

    /// Forget emitted pages, so a different profile emits its first pages.
    pub fn forget_pages(&mut self) {
        for slot in &mut self.slots {
            slot.last_emitted = None;
        }
    }

    /// An attach failure stops every query until the next generation.
    pub fn pause(&mut self) {
        self.paused = true;
    }

    fn update_visibility(&mut self, refresh: bool) {
        let shown = self.shown();
        for query in QUERIES {
            let visible = shown && self.surfaces.iter().any(|s| Query::of(*s) == query);
            let slot = &mut self.slots[query.index()];
            let entered = visible && !slot.visible;
            slot.visible = visible;
            if !visible {
                slot.pending = false;
            }
            if visible && (entered || refresh) {
                self.trigger(query);
            }
        }
    }

    fn trigger_visible(&mut self, which: impl Fn(Query) -> bool) {
        for query in QUERIES {
            if which(query) && self.slots[query.index()].visible {
                self.trigger(query);
            }
        }
    }

    /// A trigger during a request becomes its single follow-up.
    fn trigger(&mut self, query: Query) {
        let slot = &mut self.slots[query.index()];
        if slot.in_flight.is_some() {
            slot.follow_up = true;
        } else {
            slot.pending = true;
        }
    }

    fn in_flight(&self) -> usize {
        self.slots.iter().filter(|s| s.in_flight.is_some()).count()
    }

    /// When `query` may start next, if it is waiting for anything.
    fn due_at(&self, query: Query, now: Instant) -> Option<Instant> {
        let slot = &self.slots[query.index()];
        if !slot.visible || slot.in_flight.is_some() {
            return None;
        }
        let due = if slot.pending {
            now
        } else if query.timed() {
            slot.last_done.map_or(now, |done| done + self.cadence())
        } else {
            return None;
        };
        Some(
            slot.not_before
                .map_or(due, |not_before| due.max(not_before)),
        )
    }

    /// Queries to request now, marked in flight for the current generation.
    pub fn start(&mut self, now: Instant) -> Vec<Query> {
        let mut started = Vec::new();
        if self.paused || !self.shown() {
            return started;
        }
        let mut in_flight = self.in_flight();
        for query in QUERIES {
            if in_flight >= MAX_IN_FLIGHT {
                break;
            }
            if self.due_at(query, now).is_some_and(|due| due <= now) {
                let slot = &mut self.slots[query.index()];
                slot.pending = false;
                slot.in_flight = Some(self.g);
                in_flight += 1;
                started.push(query);
            }
        }
        started
    }

    /// Release an in-flight slot without recording a page or emitting (generation/instance fence).
    pub fn abandon_in_flight(&mut self, query: Query, g: u64) {
        let slot = &mut self.slots[query.index()];
        if slot.in_flight != Some(g) {
            return;
        }
        slot.in_flight = None;
        if std::mem::take(&mut slot.follow_up) {
            slot.pending = true;
        }
    }

    /// Record the answer of a request started under generation `g`. Returns the page to emit when
    /// it differs from the last emitted one. An answer from an older generation is discarded.
    pub fn complete(
        &mut self,
        now: Instant,
        query: Query,
        g: u64,
        result: Result<Value, Failure>,
    ) -> Option<Value> {
        let current = self.g;
        let slot = &mut self.slots[query.index()];
        if slot.in_flight != Some(g) {
            return None;
        }
        slot.in_flight = None;
        if std::mem::take(&mut slot.follow_up) {
            slot.pending = true;
        }
        if g != current {
            return None;
        }
        match result {
            Ok(page) => {
                slot.last_done = Some(now);
                slot.backoff = None;
                slot.not_before = None;
                if slot.last_emitted.as_ref() == Some(&page) {
                    return None;
                }
                slot.last_emitted = Some(page.clone());
                Some(page)
            }
            Err(Failure::Other) => {
                let backoff = slot
                    .backoff
                    .map_or(MIN_BACKOFF, |previous| (previous * 2).min(MAX_BACKOFF));
                slot.last_done = Some(now);
                slot.backoff = Some(backoff);
                slot.not_before = Some(now + backoff);
                None
            }
            Err(Failure::Attach) => {
                self.paused = true;
                None
            }
        }
    }

    /// The next time `start` can return a query. `None` waits for a trigger or a completion.
    pub fn next_wake(&self, now: Instant) -> Option<Instant> {
        if self.paused || !self.shown() || self.in_flight() >= MAX_IN_FLIGHT {
            return None;
        }
        QUERIES.iter().filter_map(|q| self.due_at(*q, now)).min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const S: Duration = Duration::from_secs(1);

    fn page(n: usize) -> Value {
        json!({ "items": vec![json!({}); n], "has_more": false })
    }

    /// Requests made over `span`, stepping the clock by one second and answering each at once.
    fn requests_over(scheduler: &mut Scheduler, t0: Instant, span: u64) -> Vec<(u64, Query)> {
        let mut log = Vec::new();
        for second in 0..=span {
            let now = t0 + S * second as u32;
            for query in scheduler.start(now) {
                log.push((second, query));
                scheduler.complete(now, query, scheduler.g, Ok(page(1)));
            }
        }
        log
    }

    #[test]
    fn nothing_polls_without_a_visible_surface() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        assert!(s.start(t0).is_empty());
        assert_eq!(s.next_wake(t0), None);
        s.mutation_acknowledged();
        s.set_focused(false);
        s.set_focused(true);
        assert!(requests_over(&mut s, t0, 60).is_empty());
    }

    #[test]
    fn focused_cadence_is_five_seconds_and_unfocused_fifteen() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge, Surface::HomeNeedsYou], true, false);
        let seconds: Vec<u64> = requests_over(&mut s, t0, 60).iter().map(|r| r.0).collect();
        assert_eq!(seconds, (0..=60).step_by(5).collect::<Vec<_>>());

        let mut s = Scheduler::new(1);
        s.set_focused(false);
        s.set_surfaces(&[Surface::InboxBadge], true, false);
        let seconds: Vec<u64> = requests_over(&mut s, t0, 60).iter().map(|r| r.0).collect();
        assert_eq!(seconds, [0, 15, 30, 45, 60]);
    }

    #[test]
    fn hidden_or_minimized_windows_do_not_poll_and_showing_refreshes_at_once() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::HomeRunning], false, false);
        assert!(requests_over(&mut s, t0, 30).is_empty());
        s.set_surfaces(&[Surface::HomeRunning], true, false);
        assert_eq!(s.start(t0 + S * 31), [Query::Running]);
        s.complete(t0 + S * 31, Query::Running, 1, Ok(page(0)));

        s.set_minimized(true);
        assert_eq!(s.next_wake(t0 + S * 32), None);
        assert!(s.start(t0 + S * 50).is_empty());
        s.set_minimized(false);
        assert_eq!(
            s.start(t0 + S * 50),
            [Query::Running],
            "immediate on restore"
        );
    }

    #[test]
    fn overlapping_triggers_share_one_request_and_one_follow_up() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge], true, false);
        assert_eq!(s.start(t0), [Query::Inbox]);
        for _ in 0..5 {
            s.mutation_acknowledged();
            s.set_surfaces(&[Surface::InboxBadge], true, true);
            assert!(s.start(t0).is_empty(), "single flight");
        }
        s.complete(t0 + S, Query::Inbox, 1, Ok(page(1)));
        assert_eq!(s.start(t0 + S), [Query::Inbox], "one follow-up");
        s.complete(t0 + S, Query::Inbox, 1, Ok(page(1)));
        assert!(s.start(t0 + S).is_empty());
        assert_eq!(s.next_wake(t0 + S), Some(t0 + S * 6));
    }

    #[test]
    fn at_most_two_requests_are_in_flight() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        let all = [
            Surface::InboxBadge,
            Surface::HomeRunning,
            Surface::HomeRecent,
            Surface::History,
        ];
        s.set_surfaces(&all, true, false);
        assert_eq!(s.start(t0), [Query::Inbox, Query::Running]);
        assert!(s.start(t0).is_empty());
        assert_eq!(s.next_wake(t0), None, "a completion wakes the scheduler");
        s.complete(t0, Query::Running, 1, Ok(page(0)));
        assert_eq!(s.start(t0), [Query::Recent]);
        s.complete(t0, Query::Inbox, 1, Ok(page(0)));
        assert_eq!(s.start(t0), [Query::History]);
        assert!(s.start(t0).is_empty());
    }

    #[test]
    fn only_changed_pages_are_emitted() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::HomeRecent], true, false);
        s.start(t0);
        assert_eq!(s.complete(t0, Query::Recent, 1, Ok(page(1))), Some(page(1)));
        s.start(t0 + S * 5);
        assert_eq!(s.complete(t0 + S * 5, Query::Recent, 1, Ok(page(1))), None);
        s.start(t0 + S * 10);
        assert_eq!(
            s.complete(t0 + S * 10, Query::Recent, 1, Ok(page(2))),
            Some(page(2))
        );
    }

    #[test]
    fn errors_back_off_one_query_from_five_to_sixty_seconds() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge, Surface::HomeRunning], true, false);
        let mut inbox = Vec::new();
        let mut running = 0;
        for second in 0..=200u32 {
            let now = t0 + S * second;
            for query in s.start(now) {
                if query == Query::Inbox {
                    inbox.push(second);
                    s.complete(now, query, 1, Err(Failure::Other));
                } else {
                    running += 1;
                    s.complete(now, query, 1, Ok(page(0)));
                }
            }
        }
        assert_eq!(inbox, [0, 5, 15, 35, 75, 135, 195]);
        assert_eq!(running, 41, "the other query keeps its cadence");

        // Success resets the backoff.
        let now = t0 + S * 255;
        assert_eq!(s.start(now), [Query::Inbox, Query::Running]);
        s.complete(now, Query::Inbox, 1, Ok(page(0)));
        s.complete(now, Query::Running, 1, Ok(page(0)));
        assert_eq!(s.next_wake(now), Some(now + S * 5));
    }

    #[test]
    fn an_attach_failure_pauses_everything_until_a_new_generation() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge, Surface::HomeRecent], true, false);
        assert_eq!(s.start(t0), [Query::Inbox, Query::Recent]);
        s.complete(t0, Query::Inbox, 1, Err(Failure::Attach));
        s.complete(t0, Query::Recent, 1, Ok(page(0)));
        assert!(s.paused());
        s.mutation_acknowledged();
        s.set_focused(false);
        s.set_focused(true);
        assert!(requests_over(&mut s, t0, 120).is_empty());
        assert_eq!(s.next_wake(t0), None);

        s.new_generation(2);
        assert_eq!(s.start(t0 + S * 121), [Query::Inbox, Query::Recent]);
    }

    #[test]
    fn answers_from_an_older_generation_are_discarded() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge], true, false);
        assert_eq!(s.start(t0), [Query::Inbox]);
        s.new_generation(2);
        assert!(s.start(t0).is_empty(), "the old request still counts");
        assert_eq!(s.complete(t0, Query::Inbox, 1, Ok(page(3))), None);
        assert_eq!(
            s.start(t0),
            [Query::Inbox],
            "the trigger of the new generation"
        );
        assert_eq!(s.complete(t0, Query::Inbox, 2, Ok(page(3))), Some(page(3)));
        // An attach failure of the old generation does not pause the new one.
        s.start(t0 + S * 5);
        s.complete(t0 + S * 5, Query::Inbox, 1, Err(Failure::Attach));
        assert!(!s.paused());
    }

    #[test]
    fn history_has_no_timer_and_refreshes_on_entry_focus_and_refresh() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::History], true, false);
        let log = requests_over(&mut s, t0, 120);
        assert_eq!(log, [(0, Query::History)], "entry only");
        s.mutation_acknowledged();
        s.new_generation(2);
        assert!(s.start(t0 + S * 121).is_empty());
        s.set_focused(false);
        s.set_focused(true);
        assert_eq!(s.start(t0 + S * 122), [Query::History]);
        s.complete(t0 + S * 122, Query::History, 2, Ok(page(0)));
        s.set_surfaces(&[Surface::History], true, true);
        assert_eq!(s.start(t0 + S * 123), [Query::History]);
        s.complete(t0 + S * 123, Query::History, 2, Ok(page(0)));
        s.set_surfaces(&[], true, false);
        s.set_surfaces(&[Surface::History], true, false);
        assert_eq!(s.start(t0 + S * 124), [Query::History], "entry again");
    }

    #[test]
    fn abandon_in_flight_releases_the_slot_and_honors_follow_up() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::InboxBadge, Surface::HomeRunning], true, false);
        assert_eq!(s.start(t0).len(), 2);
        assert_eq!(s.in_flight(), 2);
        s.abandon_in_flight(Query::Inbox, 1);
        assert_eq!(s.in_flight(), 1);
        assert_eq!(
            s.complete(t0, Query::Inbox, 1, Ok(page(99))),
            None,
            "completion after abandon is ignored"
        );
        s.mutation_acknowledged();
        assert_eq!(s.start(t0 + S), [Query::Inbox]);
    }

    #[test]
    fn mutations_and_generations_refresh_the_timed_queries_at_once() {
        let t0 = Instant::now();
        let mut s = Scheduler::new(1);
        s.set_surfaces(&[Surface::HomeRunning], true, false);
        s.start(t0);
        s.complete(t0, Query::Running, 1, Ok(page(0)));
        s.mutation_acknowledged();
        assert_eq!(s.start(t0 + S), [Query::Running]);
        s.complete(t0 + S, Query::Running, 1, Ok(page(0)));
        s.new_generation(2);
        assert_eq!(s.start(t0 + S * 2), [Query::Running]);
    }
}
