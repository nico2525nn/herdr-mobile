//! The Herdr event subscription and the periodic resync.

use super::*;

use std::time::Duration;

use tokio::time::{interval_at, sleep, Instant, MissedTickBehavior};

use crate::herdr::EventSubscription;

const RECONCILE_EVERY: Duration = Duration::from_secs(60);
/// Passive events in a row before the snapshot is refetched anyway.
const MAX_PASSIVE: u32 = 30;

struct Backoff(Duration);

impl Backoff {
    const FIRST: Duration = Duration::from_millis(500);
    const MAX: Duration = Duration::from_secs(15);

    async fn wait(&mut self) {
        sleep(self.0).await;
        self.0 = (self.0 * 2).min(Self::MAX);
    }

    fn reset(&mut self) {
        self.0 = Self::FIRST;
    }
}

/// Why one event subscription ended.
enum Ended {
    /// A structural event rebuilt the cache. `pane.agent_status_changed` needs
    /// concrete pane ids, so the new pane set needs a new subscription.
    Structural,
    /// The stream broke, or an event could not be applied: the cache may have
    /// holes.
    Broken,
}

/// Subscription loop: keeps the cache current and broadcasts semantic events.
/// On `events_lost` or any socket failure it refetches, tells every Android subscriber the
/// cache is untrustworthy (`snapshot.required`), and resubscribes with backoff.
pub async fn run_resync_loop(cache: Arc<SessionCache>, bus: Arc<EventBus>) {
    let mut backoff = Backoff(Backoff::FIRST);
    // A structural event already rebuilt the cache; the resubscribe path must
    // not rebuild it a second time just to list the new pane set.
    let mut fresh = false;
    loop {
        // Refresh first so the subscription covers exactly the panes we know.
        if !std::mem::take(&mut fresh) {
            match cache.refresh_from_herdr().await {
                Ok(summary) => info!(revision = summary.revision, "resynced session cache from herdr"),
                Err(e) => {
                    cache.mark_herdr_down(format!("{e:#}"));
                    warn!("resync failed ({e:#}); retrying in {}ms", backoff.0.as_millis());
                    backoff.wait().await;
                    continue;
                }
            }
        }
        let subscription = match cache.herdr_client().subscribe(all_subscriptions(&cache.pane_ids())).await {
            Ok(subscription) => subscription,
            Err(e) => {
                cache.mark_herdr_down(format!("{e:#}"));
                warn!("herdr subscribe failed ({e:#}); retrying in {}ms", backoff.0.as_millis());
                backoff.wait().await;
                continue;
            }
        };
        backoff.reset();
        match follow(&cache, &bus, subscription).await {
            // The cache was just rebuilt authoritatively. Invalidating it here
            // too would force a second client refetch on every pane/tab
            // open/close, flap /v1/health, and delay the new subscription.
            Ended::Structural => fresh = true,
            Ended::Broken => {
                // Mark the cache down BEFORE asking clients to refetch. The
                // other order let a client win the race and receive the old
                // cache as a 200 snapshot, then claim CONNECTED from data the
                // daemon already knew was suspect.
                cache.mark_herdr_down("event stream disconnected".to_string());
                bus.broadcast_snapshot_required(&cache);
                backoff.wait().await;
            }
        }
    }
}

/// Applies one subscription's events to the cache until it has to be renewed.
async fn follow(cache: &SessionCache, bus: &EventBus, mut subscription: EventSubscription) -> Ended {
    // Tokio's first interval tick is immediate; don't run a third full
    // reconcile right after subscribe and the structural refresh.
    let mut reconcile = interval_at(Instant::now() + RECONCILE_EVERY, RECONCILE_EVERY);
    reconcile.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut passive = 0;
    loop {
        let event = tokio::select! {
            biased;
            _ = reconcile.tick() => {
                match cache.reconcile().await {
                    Ok(events) => publish_all(cache, bus, events),
                    Err(e) => {
                        warn!("reconcile failed ({e:#}); breaking to resubscribe");
                        return Ended::Broken;
                    }
                }
                // Consistency tick last: the hash covers the catch-up events.
                bus.publish(cache, cache.tick_event());
                continue;
            }
            event = subscription.next_event() => event,
        };
        let event = match event {
            Ok(Some(event)) => event,
            Ok(None) => {
                warn!("herdr closed the event stream; resubscribing");
                return Ended::Broken;
            }
            Err(e) => {
                warn!("herdr event stream broke ({e:#}); resubscribing");
                return Ended::Broken;
            }
        };
        if is_passive(&event.name) {
            passive += 1;
            if passive >= MAX_PASSIVE {
                debug!("{MAX_PASSIVE} passive events accumulated; refetching snapshot");
                if let Err(e) = cache.refresh_from_herdr().await {
                    warn!("passive refetch failed ({e:#}); breaking to resubscribe");
                    return Ended::Broken;
                }
                passive = 0;
            }
            continue;
        }
        passive = 0;
        match cache.apply_herdr_event(&event).await {
            Ok(events) => publish_all(cache, bus, events),
            Err(e) => {
                warn!("failed to apply herdr event ({e:#}); breaking to resubscribe");
                return Ended::Broken;
            }
        }
        if is_structural(&event.name) {
            debug!("structural event; resubscribing with fresh pane set");
            return Ended::Structural;
        }
    }
}

fn publish_all(cache: &SessionCache, bus: &EventBus, events: Vec<SemanticEvent>) {
    for event in events {
        bus.publish(cache, event);
    }
}

fn is_structural(name: &str) -> bool {
    matches!(
        name,
        "pane_created" | "pane_closed" | "tab_created" | "tab_closed" | "workspace_created" | "workspace_closed" | "pane_exited"
    )
}

fn is_passive(name: &str) -> bool {
    // NOTE: pane_exited is DELIBERATELY absent: herdr deletes the tab on exit
    // but emits only pane_exited (no tab_closed follows) — skipping it strands
    // dead tabs. It routes to apply_exit_diff below.
    matches!(
        name,
        "pane_updated"
            | "pane_focused"
            | "pane_moved"
            | "pane_output_changed"
            | "tab_focused"
            | "workspace_updated"
            | "workspace_metadata_updated"
            | "workspace_focused"
            | "layout_updated"
    )
}

fn all_subscriptions(pane_ids: &[String]) -> Vec<serde_json::Value> {
    // Deliberately narrow: high-frequency passive events (`pane.updated`, focus, output,
    // scroll) would flood the retained history and get this slow reader disconnected.
    // Status and structure are all the Android client renders; anything else heals on the
    // next structural refetch.
    let mut subs: Vec<serde_json::Value> = [
        "workspace.created",
        "workspace.renamed",
        "workspace.closed",
        "tab.created",
        "tab.renamed",
        "tab.closed",
        "tab.moved",
        "workspace.moved",
        "workspace.reordered",
        "pane.created",
        "pane.closed",
        "pane.exited",
        // Global (pane-scoped form kills the connection): agent registration
        // carries the harness name + final status, otherwise unreachable.
        "pane.agent_detected",
    ]
    .iter()
    .map(|t| serde_json::json!({"type": t}))
    .collect();
    // `pane.agent_status_changed` requires a concrete pane id: subscribe to every pane we
    // know about. Structural events carry no pane list, so the loop refetches the snapshot
    // and resubscribes with the fresh pane set whenever structure changes.
    for pane_id in pane_ids {
        subs.push(serde_json::json!({"type": "pane.agent_status_changed", "pane_id": pane_id}));
        // Desktop scrollbar/wheel changes must reach the phone; otherwise its
        // next relative scroll starts from a stale base and jumps.
        subs.push(serde_json::json!({"type": "pane.scroll_changed", "pane_id": pane_id}));
    }
    subs
}
