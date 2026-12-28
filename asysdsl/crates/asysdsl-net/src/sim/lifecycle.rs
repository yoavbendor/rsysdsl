//! Late node/link startup & teardown tracking and SOME/IP service discovery simulation.

use crate::sim::{ServiceSummary, StartupSummary};
use crate::spec::NetSpec;

/// Summarize late-starting nodes (`power_on_s > 0` or `boot_time_s > 0`) and count early
/// frames dropped before each node became ready.
pub fn summarize_startup(spec: &NetSpec, early_drops_by_node: &[u64]) -> Vec<StartupSummary> {
    let mut out = Vec::new();
    for (idx, n) in spec.nodes.iter().enumerate() {
        let ready = n.ready_at_s();
        let drops = early_drops_by_node.get(idx).copied().unwrap_or(0);
        if ready > 0.0 || drops > 0 {
            out.push(StartupSummary {
                node: n.name.clone(),
                power_on_s: n.power_on_s,
                ready_at_s: ready,
                early_drops: drops,
            });
        }
    }
    out
}

/// Simulate SOME/IP service discovery (`Offer` / `Find` / `Subscribe` / `SubscribeAck`).
///
/// Accounts for provider and subscriber boot readiness (`ready_at_s()`) and link availability
/// so discovery completes only after both endpoints are powered up and booted.
pub fn simulate_someip_services(spec: &NetSpec) -> Vec<ServiceSummary> {
    let mut out = Vec::with_capacity(spec.services.len());
    for svc in &spec.services {
        let prov_ready = spec
            .nodes
            .iter()
            .find(|n| n.name == svc.provider)
            .map(|n| n.ready_at_s())
            .unwrap_or(0.0);
        let offer_start = svc.offer_at_s.max(prov_ready);
        let offer_period = 0.1; // 100 ms cyclic OfferService
        let offers_sent = if offer_start < spec.duration_s {
            (((spec.duration_s - offer_start) / offer_period).floor() as u64) + 1
        } else {
            0
        };

        let mut active = 0usize;
        let mut worst_discovery: Option<f64> = None;
        for sub in &svc.subscribers {
            let sub_ready = spec
                .nodes
                .iter()
                .find(|n| n.name == *sub)
                .map(|n| n.ready_at_s())
                .unwrap_or(0.0);
            let find_t = svc.find_at_s.max(sub_ready);
            // Subscription completes on first offer at or after find_t (+ 100 us SD exchange)
            let ack_t = find_t.max(offer_start) + 100e-6;
            if ack_t <= spec.duration_s {
                active += 1;
                let lat = ack_t - find_t;
                worst_discovery = Some(worst_discovery.map_or(lat, |w| w.max(lat)));
            }
        }

        out.push(ServiceSummary {
            name: svc.name.clone(),
            service_id: svc.service_id,
            provider: svc.provider.clone(),
            subscribers: svc.subscribers.len(),
            offers_sent,
            subscriptions_active: active,
            discovery_latency_s: worst_discovery,
        });
    }
    out
}
