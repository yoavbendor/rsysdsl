//! A run whose model stays live: the Rust [`Network`] the run was built from is kept, can be
//! read and changed between steps of the run, and the simulator takes each change from the
//! model (DESIGN 2026-12-18, step 2).

use super::model_map::{Diff, ModelMap};
use super::*;
use crate::net::{Evidence, LawInputs, Network};

/// A simulation that holds its model.
///
/// ```no_run
/// use sysml_net::net::reference::baseline8;
/// use sysml_net::sim::LiveSim;
///
/// let mut live = LiveSim::new(baseline8()).unwrap();
/// live.run_until(3.0).unwrap();
/// live.edit(|net| {
///     net.link_mut("trunk")?.bit_error_rate = 1e-7;
///     Ok(())
/// })
/// .unwrap();
/// live.run_until(5.0).unwrap(); // the trunk is noisy from t = 3 s
/// let summary = live.finish().unwrap();
/// ```
pub struct LiveSim {
    model: Network,
    sim: NetSim,
    /// Changes applied so far: (true time s, what changed).
    pub changes: Vec<(f64, String)>,
    law_step_ns: u64,
    next_law_ns: u64,
    /// Each simulator port's busy time at the last law step.
    last_busy_ns: Vec<u64>,
    /// Each simulator port's served bandwidth over the last law step.
    last_served: Vec<f64>,
    /// Where each model instance is in the simulator.
    map: ModelMap,
    /// The model may differ from the run; the next `run_until` takes it in.
    dirty: bool,
}

/// Default law step: 10 ms.
pub const DEFAULT_LAW_STEP_S: f64 = 0.01;

impl LiveSim {
    pub fn new(model: Network) -> Result<Self, String> {
        let sim = NetSim::new(model.to_spec()?)?;
        let ports = sim.ports.len();
        let map = ModelMap::new(&model, &sim);
        let mut live = Self {
            model,
            sim,
            changes: Vec::new(),
            law_step_ns: s_to_ns(DEFAULT_LAW_STEP_S),
            next_law_ns: s_to_ns(DEFAULT_LAW_STEP_S),
            last_busy_ns: vec![0; ports],
            last_served: vec![0.0; ports],
            map,
            dirty: false,
        };
        live.record_dynamic_values(0);
        live.publish_all();
        Ok(live)
    }

    /// Capture both directions at the matching modeled ports.
    pub fn capture_ports(&mut self, globs: &[String], sink: Box<dyn CaptureSink>) -> Vec<String> {
        self.sim.capture_ports(globs, sink)
    }

    /// Flush capture records, including ones still held for timestamp ordering.
    pub fn finish_capture(&mut self) -> std::io::Result<u64> {
        self.sim.finish_capture()
    }

    /// Inject an external full-size packet into `(node, port)` at simulation time `at_ns`.
    pub fn inject_external(
        &mut self,
        at_ns: u64,
        node: &str,
        port: &str,
        packet: Arc<crate::net::packet::Packet>,
        pcp: u8,
    ) -> Result<u64, String> {
        self.sim.inject_external(at_ns, node, port, packet, pcp)
    }

    /// Register a callback invoked whenever an external packet is delivered to an end station.
    pub fn set_external_rx_handler(&mut self, handler: Box<dyn FnMut(ExternalDelivery)>) {
        self.sim.set_external_rx_handler(handler);
    }

    /// Enable or disable external TX replacement and gPTP channeling on `(node, port)`.
    pub fn set_port_external_mode(
        &mut self,
        node: &str,
        port: &str,
        replace_tx: bool,
        ptp_channel: bool,
    ) -> Result<(), String> {
        self.sim
            .set_port_external_mode(node, port, replace_tx, ptp_channel)
    }

    /// Read `(replace_tx, ptp_channel)` configured on `(node, port)`.
    pub fn port_external_mode(&self, node: &str, port: &str) -> Result<(bool, bool), String> {
        self.sim.port_external_mode(node, port)
    }

    /// Register a callback invoked when a peer sends a gPTP frame to a channeled external port.
    pub fn set_external_ptp_tx_handler(&mut self, handler: Box<dyn FnMut(ExternalPtpFrame)>) {
        self.sim.set_external_ptp_tx_handler(handler);
    }

    /// Remove any registered external gPTP TX callback.
    pub fn clear_external_ptp_tx_handler(&mut self) {
        self.sim.clear_external_ptp_tx_handler();
    }

    /// Inject an external Ethernet gPTP frame (`0x88f7`) into `(node, port)` at `at_ns`.
    pub fn inject_external_ptp(
        &mut self,
        at_ns: u64,
        node: &str,
        port: &str,
        raw_eth_frame: Vec<u8>,
    ) -> Result<u64, String> {
        self.sim
            .inject_external_ptp(at_ns, node, port, raw_eth_frame)
    }

    /// Grandmaster TAI time (ns since PTP epoch) and rate ratio for domain `dom`.
    pub fn domain_gm_sync_info(&self, dom: usize) -> Option<(i64, f64)> {
        self.sim.domain_gm_sync_info(dom)
    }

    /// Run the model's laws every `step_s` (default [`DEFAULT_LAW_STEP_S`]).
    pub fn with_law_step(mut self, step_s: f64) -> Self {
        self.law_step_ns = s_to_ns(step_s).max(1);
        self.next_law_ns = self.sim.now_ns + self.law_step_ns;
        self
    }

    /// The live model: its values are the run's parameters.
    pub fn model(&self) -> &Network {
        &self.model
    }

    /// Change the model now, at the time the run has reached, and return what changed in the
    /// run (also added to [`Self::changes`]).
    ///
    /// Either all of the edit applies or none of it: if `f` fails, the model cannot be lowered,
    /// or the run cannot take the change, the model is left as it was and the run is untouched.
    pub fn edit(
        &mut self,
        f: impl FnOnce(&mut Network) -> Result<(), String>,
    ) -> Result<Vec<String>, String> {
        let before = self.model.clone();
        match f(&mut self.model).and_then(|()| self.sync()) {
            Ok(changed) => {
                self.publish_all();
                Ok(changed)
            }
            Err(e) => {
                self.model = before;
                Err(e)
            }
        }
    }

    /// Change the model; the change takes effect at the next [`Self::run_until`] or
    /// [`Self::finish`], at the time the run has reached. A refused change stays in the model.
    #[deprecated(
        note = "use `edit`: it applies the change at once, or undoes it and returns the error"
    )]
    pub fn model_mut(&mut self) -> &mut Network {
        self.dirty = true;
        &mut self.model
    }

    pub fn sim(&self) -> &NetSim {
        &self.sim
    }

    #[cfg(test)]
    pub(super) fn sim_mut(&mut self) -> &mut NetSim {
        &mut self.sim
    }

    /// Check the resolved network used by this run and report analytic queue
    /// backlog and delay bounds when the analysis can model its traffic.
    pub fn check_network(&self) -> (Vec<crate::check::Finding>, Option<super::BurstReport>) {
        crate::check::check_all(&self.sim.spec)
    }

    pub fn now_s(&self) -> f64 {
        self.sim.now_s()
    }

    /// Multicast source node indices, names and nominal payload bit rates.
    /// Count each multicast group's transmission once, regardless of listener count.
    pub fn multicast_sources(&self) -> Vec<(usize, &str, f64)> {
        let mut rates = std::collections::BTreeMap::new();
        for stream in &self.sim.streams {
            if matches!(stream.mcast, Some((_, true))) {
                let traffic = &self.sim.spec.streams[stream.spec_ix].traffic;
                *rates.entry(stream.talker).or_insert(0.0) +=
                    8.0 * traffic.bytes_per_frame / traffic.period_s;
            }
        }
        rates
            .into_iter()
            .map(|(node, rate)| (node, self.sim.spec.nodes[node].name.as_str(), rate))
            .collect()
    }

    /// Adjust all multicast sources from each source's next frame release.
    pub fn set_multicast_load(&mut self, multiplier: f64) -> Result<(), String> {
        self.set_multicast_source_load(None, multiplier)
    }

    /// Adjust one multicast source, or all sources when no node is specified.
    /// The node index refers to the run's model. Already scheduled datagrams
    /// keep their release times.
    pub fn set_multicast_source_load(
        &mut self,
        talker: Option<usize>,
        multiplier: f64,
    ) -> Result<(), String> {
        if !(1.0..=32.0).contains(&multiplier) {
            return Err("multicast load must be between 1× and 32×".into());
        }
        let mut found = false;
        let mut changed = false;
        for stream in &mut self.sim.streams {
            if stream.mcast.is_some() && talker.is_none_or(|node| node == stream.talker) {
                found = true;
                if stream.load_multiplier.unwrap_or(1.0) != multiplier {
                    stream.load_multiplier = Some(multiplier);
                    changed = true;
                }
            }
        }
        if !found && talker.is_some() {
            return Err("selected node is not a multicast source".into());
        }
        if changed {
            let source = talker.map_or("all multicast sources", |node| {
                self.sim.spec.nodes[node].name.as_str()
            });
            self.changes
                .push((self.now_s(), format!("{source} load = {multiplier}×")));
        }
        Ok(())
    }

    /// A node's clock in one gPTP domain.
    pub(crate) fn clock_in(&self, node: usize, domain: usize) -> crate::net::ClockLive {
        let clock = &self.sim.nodes[node].domains[domain];
        model_map::domain_live(clock, domain, &self.sim)
    }

    /// Count the traffic from here on, for the three reads below. A run that nobody watches
    /// does not pay for it.
    pub(crate) fn count_traffic(&mut self) {
        self.sim.count_traffic = true;
    }

    /// Queue admissions since the last read, by actual ingress and egress.
    pub(crate) fn take_forwarding(&mut self) -> Vec<(usize, usize, bool, u64, u64)> {
        let mut rows: Vec<_> = std::mem::take(&mut self.sim.forwarding)
            .into_iter()
            .map(|((a, b, multicast), (frames, bytes))| (a, b, multicast, frames, bytes))
            .collect();
        rows.sort_by_key(|row| (row.0, row.1, row.2));
        rows
    }

    /// Timing transmissions and accepted clock receipts; None denotes the local clock.
    pub(crate) fn take_timing_activity(&mut self) -> Vec<crate::view::TimingRow> {
        let mut rows: Vec<_> = std::mem::take(&mut self.sim.timing_activity)
            .into_iter()
            .map(|((a, b, domain), (frames, bytes))| (a, b, domain, frames, bytes))
            .collect();
        rows.sort_by_key(|r| (r.0, r.1, r.2));
        rows
    }

    /// Actual wire transmissions, with a domain for gPTP and None for data.
    pub(crate) fn take_wire_activity(&mut self) -> Vec<(usize, Option<u8>, u64, u64)> {
        let mut rows: Vec<_> = std::mem::take(&mut self.sim.wire_activity)
            .into_iter()
            .map(|((port, domain), (frames, bytes))| (port, domain, frames, bytes))
            .collect();
        rows.sort_by_key(|r| (r.0, r.1));
        rows
    }

    /// Return egress queue peaks since the last read, seeding the next interval
    /// with the bytes still waiting. The order matches the simulator's ports.
    pub(crate) fn take_queue_peaks(&mut self) -> Vec<[u64; 8]> {
        self.sim
            .ports
            .iter_mut()
            .map(|port| std::mem::replace(&mut port.queue_peaks_b, port.q_bytes))
            .collect()
    }

    /// The same for the task queues of the management controllers, by simulator node.
    pub(crate) fn take_management_peaks(&mut self) -> Vec<u32> {
        let mcu = |n: &mut NodeRt| n.mcu.as_mut().map_or(0, |m| m.take_queue_peak());
        self.sim.nodes.iter_mut().map(mcu).collect()
    }

    /// Apply model changes, then run to true time `t_s`, running the model's laws every law
    /// step on the way.
    pub fn run_until(&mut self, t_s: f64) -> Result<(), String> {
        self.sync_if_dirty()?;
        let target = s_to_ns(t_s).min(self.sim.duration_ns);
        while self.next_law_ns <= target {
            let t = self.next_law_ns;
            self.sim.advance_to(t);
            self.law_step(t)?;
            self.next_law_ns += self.law_step_ns;
        }
        self.sim.advance_to(target);
        self.publish_all();
        Ok(())
    }

    /// [`Self::run_until`], also publishing the run state into the model every `sample_s` of
    /// true time on the way and handing the model and the time (s) to `f` each time. This is
    /// how a viewer follows a run from the model's instances.
    pub fn run_until_sampled(
        &mut self,
        t_s: f64,
        sample_s: f64,
        mut f: impl FnMut(&Network, f64),
    ) -> Result<(), String> {
        self.sync_if_dirty()?;
        self.sample_until(t_s, sample_s, |live| f(&live.model, live.sim.now_s()))
    }

    /// The same for a reader that needs more than the model shows.
    pub(crate) fn sample_until(
        &mut self,
        t_s: f64,
        sample_s: f64,
        mut f: impl FnMut(&Self),
    ) -> Result<(), String> {
        let target = s_to_ns(t_s).min(self.sim.duration_ns);
        let step = s_to_ns(sample_s).max(1);
        while self.sim.now_ns < target {
            let t = (self.sim.now_ns + step).min(target);
            while self.next_law_ns <= t {
                let law = self.next_law_ns;
                self.sim.advance_to(law);
                self.law_step(law)?;
                self.next_law_ns += self.law_step_ns;
            }
            self.sim.advance_to(t);
            self.publish_all();
            f(self);
        }
        Ok(())
    }

    /// Apply model changes, run to the end and summarize. The requirements' `evidence` is
    /// filled in from the verdicts.
    pub fn finish(&mut self) -> Result<RunSummary, String> {
        self.run_until(self.sim.duration_s())?;
        let summary = self.sim.finish();
        for r in &mut self.model.requirements {
            r.evidence = summary
                .requirements
                .iter()
                .find(|v| v.id == r.id)
                .map(|v| Evidence {
                    pass: v.pass,
                    measured: v.measured.clone(),
                    limit: v.limit.clone(),
                });
        }
        Ok(summary)
    }

    /// Stop a continuing run at its current simulation time.
    pub fn stop(&mut self) -> Result<RunSummary, String> {
        let now = self.now_s();
        self.edit(|model| {
            model.sim.duration_s = now;
            Ok(())
        })?;
        self.finish()
    }

    /// Limit the observer data retained by a long-running visual preview.
    /// The cumulative delivery and clock counters are kept. Reported latency
    /// percentiles use the most recent retained deliveries.
    pub fn trim_preview_samples(&mut self) {
        for stream in &mut self.sim.streams {
            let discard = stream.latencies_ns.len().saturating_sub(4096);
            if discard != 0 {
                stream.latencies_ns.drain(..discard);
            }
            let e2e_discard = stream.e2e_latencies_ns.len().saturating_sub(4096);
            if e2e_discard != 0 {
                stream.e2e_latencies_ns.drain(..e2e_discard);
            }
            let cutoff = self.sim.now_ns.saturating_sub(60_000_000_000);
            stream.frames.retain(|_, frame| frame.release_t >= cutoff);
        }
    }

    /// Stream this run's observer logs into a run directory (`parquet` / `arrows` / `jsonl`).
    pub fn stream_to(
        &mut self,
        dir: &std::path::Path,
        fmt: crate::columnar::RunFormat,
    ) -> Result<(), String> {
        self.sim
            .obs
            .stream_to(dir, fmt)
            .map_err(|e| format!("failed to create run directory '{}': {e}", dir.display()))
    }

    /// Drain queued frames from `feeder` up to `target_ns` (clamped by the feeder's horizon and
    /// run duration) and advance the simulation to that timestamp. Returns the number of frames
    /// injected.
    pub fn step_with_feed(
        &mut self,
        feeder: &mut crate::feed::PcapNgFeeder,
        target_ns: u64,
    ) -> Result<usize, String> {
        let clamped = target_ns
            .min(feeder.sim_horizon_ns())
            .min(self.sim.duration_ns);
        let injected = feeder.drain_into(self, clamped)?;
        if clamped > self.sim.now_ns {
            self.run_until(clamped as f64 * 1e-9)?;
        }
        Ok(injected)
    }

    /// Run a simulation fed by a streaming PCAPNG `reader` (file, pipe, FIFO, or stdin),
    /// optionally writing outbound channeled gPTP + [`crate::feed::SyncCredit`] PCAPNG blocks to
    /// `writer`, paced by `opts.speed`.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn run_with_feed<R: std::io::Read + Send + 'static>(
        &mut self,
        mut reader: R,
        mut writer: Option<&mut dyn std::io::Write>,
        config: crate::feed::FeedConfig,
        opts: crate::feed::FeedRunOptions,
    ) -> Result<(RunSummary, crate::feed::FeedStats), String> {
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        enum Chunk {
            Bytes(Vec<u8>),
            Eof,
            Err(String),
        }

        let mut feeder = crate::feed::PcapNgFeeder::new(config)?;
        feeder.apply_port_modes(self)?;
        feeder.attach_ptp_egress(self);
        let pacer = crate::feed::SpeedPacer::new(opts.speed, 0, self.sim.now_ns)?;
        let step_ns = opts.step_ns.max(1);
        let poll_dur = Duration::from_millis(opts.poll_sleep_ms.max(1));
        let chunk_sz = opts.read_chunk_bytes.max(1024);

        let (tx, rx) = mpsc::sync_channel::<Chunk>(64);
        std::thread::spawn(move || {
            let mut buf = vec![0u8; chunk_sz];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => {
                        let _ = tx.send(Chunk::Eof);
                        break;
                    }
                    Ok(n) => {
                        if tx.send(Chunk::Bytes(buf[..n].to_vec())).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let _ = tx.send(Chunk::Err(e.to_string()));
                        break;
                    }
                }
            }
        });

        let wall_start = Instant::now();
        let mut reader_done = false;
        // Reserve enough frame headroom for a full chunk of minimum-sized Ethernet frames.
        let min_frame_headroom = (chunk_sz / 64).clamp(16, 1024);
        loop {
            while feeder.can_accept(chunk_sz, min_frame_headroom) {
                match rx.try_recv() {
                    Ok(Chunk::Bytes(b)) => {
                        feeder.push_bytes(&b)?;
                    }
                    Ok(Chunk::Eof) => {
                        feeder.mark_eof();
                        reader_done = true;
                        break;
                    }
                    Ok(Chunk::Err(e)) => return Err(format!("PCAPNG feed read error: {e}")),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        feeder.mark_eof();
                        reader_done = true;
                        break;
                    }
                }
            }

            let wall_ns = wall_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            let duration_ns = self.sim.duration_ns;
            let horizon_ns = feeder.sim_horizon_ns();
            let target_ns = pacer.target_sim_ns(wall_ns, horizon_ns, duration_ns);
            if target_ns > self.sim.now_ns {
                let slice_ns = self.sim.now_ns.saturating_add(step_ns).min(target_ns);
                self.step_with_feed(&mut feeder, slice_ns)?;
            } else if horizon_ns == self.sim.now_ns {
                feeder.drain_into(self, self.sim.now_ns)?;
            }

            if let Some(w) = writer.as_deref_mut() {
                let out = feeder.poll_tx_bytes(self, opts.speed, false);
                if !out.is_empty() {
                    w.write_all(&out).map_err(|e| e.to_string())?;
                    w.flush().map_err(|e| e.to_string())?;
                }
            }

            if self.sim.now_ns >= duration_ns {
                break;
            }

            if target_ns <= self.sim.now_ns {
                let wait = if opts.speed > 0.0 && horizon_ns > self.sim.now_ns {
                    let next_sim = self.sim.now_ns.saturating_add(step_ns).min(horizon_ns);
                    let w_ns = wall_start.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                    let sleep_ns = pacer.sleep_ns_until(w_ns, next_sim);
                    Duration::from_nanos(sleep_ns).min(poll_dur)
                } else {
                    poll_dur
                };
                if reader_done || !feeder.can_accept(chunk_sz, min_frame_headroom) {
                    if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                } else {
                    match rx.recv_timeout(wait) {
                        Ok(Chunk::Bytes(b)) => {
                            feeder.push_bytes(&b)?;
                        }
                        Ok(Chunk::Eof) => {
                            feeder.mark_eof();
                            reader_done = true;
                        }
                        Ok(Chunk::Err(e)) => return Err(format!("PCAPNG feed read error: {e}")),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => {
                            feeder.mark_eof();
                            reader_done = true;
                        }
                    }
                }
            }
        }

        let summary = self.finish()?;
        if let Some(w) = writer {
            let out = feeder.poll_tx_bytes(self, opts.speed, true);
            if !out.is_empty() {
                w.write_all(&out).map_err(|e| e.to_string())?;
                w.flush().map_err(|e| e.to_string())?;
            }
        }
        Ok((summary, feeder.stats()))
    }

    /// The model, the simulator and the change log, for reports after the run.
    pub fn into_parts(self) -> (Network, NetSim, Vec<(f64, String)>) {
        (self.model, self.sim, self.changes)
    }

    fn sync_if_dirty(&mut self) -> Result<(), String> {
        if self.dirty {
            self.sync()?;
        }
        Ok(())
    }

    /// Lower the whole model and take it into the run.
    fn sync(&mut self) -> Result<Vec<String>, String> {
        let spec = self.model.to_spec()?;
        let now = self.sim.now_s();
        let changed = self.sim.apply_spec(&spec)?;
        self.changes
            .extend(changed.iter().map(|c| (now, c.clone())));
        self.map = ModelMap::new(&self.model, &self.sim);
        self.dirty = false;
        Ok(changed)
    }

    /// Feed each law node what its ports served since the last step, record the dynamic
    /// values, and take what the laws changed into the run.
    fn law_step(&mut self, now: u64) -> Result<(), String> {
        let dt_ns = self.law_step_ns;
        let dt_s = dt_ns as f64 * 1e-9;
        let served: Vec<f64> = (0..self.sim.ports.len())
            .map(|i| {
                let p = &self.sim.ports[i];
                (p.busy_ns - self.last_busy_ns[i]) as f64 * p.speed_bps / dt_ns as f64
            })
            .collect();
        for (i, p) in self.sim.ports.iter().enumerate() {
            self.last_busy_ns[i] = p.busy_ns;
        }
        // The laws see the run's state as of now.
        self.map
            .publish_law_nodes(&mut self.model, &self.sim, &served);
        let ambient_c = self.model.environment.ambient_c;
        for law in &mut self.map.laws {
            law.set_loads(&self.sim, &served);
            self.model.nodes[law.model_ix].part.step_laws(&LawInputs {
                t_s: now as f64 * 1e-9,
                dt_s,
                ambient_c,
                ports: &law.loads,
            });
        }
        self.record_dynamic_values(now);
        self.last_served = served;
        let taken = self.take_law_changes();
        if taken.is_err() {
            // The model now differs from the run: the next `run_until` reports it again.
            self.dirty = true;
            self.map = ModelMap::new(&self.model, &self.sim);
            self.publish_all();
        }
        taken
    }

    /// Take into the run what the laws changed in their nodes. A change of exact clock drifts
    /// alone is applied directly; anything else lowers the whole model.
    fn take_law_changes(&mut self) -> Result<(), String> {
        let mut drifts = Vec::new();
        let mut other = false;
        for law in &mut self.map.laws {
            match law.diff(self.model.nodes[law.model_ix].part.as_ref()) {
                Diff::Same => {}
                Diff::Drifts(ds) => {
                    for (clk, d) in ds {
                        drifts.push((law.sim_ix, clk, d));
                    }
                }
                Diff::Other => other = true,
            }
        }
        if other {
            self.sync()?;
        } else {
            // The simulator's node order, as `apply_spec` reports changes.
            drifts.sort_unstable_by_key(|&(ni, clk, _)| (ni, clk));
            let now = self.sim.now_s();
            for (ni, clk, d) in drifts {
                if clk == 0 {
                    self.sim.spec.nodes[ni].clock.drift_ppm = d;
                } else {
                    self.sim.spec.nodes[ni].other_clocks[clk - 1]
                        .clock
                        .drift_ppm = d;
                }
                let change = self.sim.set_clock_drift(ni, clk, d);
                self.changes.push((now, change));
            }
        }
        debug_assert!(
            self.model.to_spec().as_ref() == Ok(&self.sim.spec),
            "the run differs from the model after a law step"
        );
        Ok(())
    }

    /// Write the run's state into every node and stream of the model.
    fn publish_all(&mut self) {
        self.map
            .publish(&mut self.model, &self.sim, &self.last_served);
    }

    fn record_dynamic_values(&mut self, now: u64) {
        for (i, entry) in self.model.nodes.iter().enumerate() {
            for v in entry.part.dynamic_values() {
                let obs = &mut self.sim.obs;
                let ids = &mut self.map.dyn_ids[i];
                let id = match ids.iter().find(|(name, _)| *name == v.name) {
                    Some(&(_, id)) => id,
                    None => {
                        let path = format!("{}.{}.{}", self.sim.spec.system, entry.name, v.name);
                        let id = obs.num(path, v.unit, v.value);
                        ids.push((v.name, id));
                        id
                    }
                };
                obs.set(now, id, v.value);
            }
        }
    }
}

/// Fields that may change during a run, copied from `from` into `to`.
pub(crate) fn copy_live_fields(from: &NetSpec, to: &mut NetSpec) {
    for (a, b) in from.nodes.iter().zip(to.nodes.iter_mut()) {
        b.egress_shaper = a.egress_shaper;
        b.clock.drift_ppm = a.clock.drift_ppm;
        for (ac, bc) in a.other_clocks.iter().zip(b.other_clocks.iter_mut()) {
            bc.clock.drift_ppm = ac.clock.drift_ppm;
        }
        if let (Some(x), Some(y)) = (&a.bridge, &mut b.bridge) {
            y.shared_buffer_b = x.shared_buffer_b;
            y.fabric_latency = x.fabric_latency;
            if let (Some(x), Some(y)) = (&x.management, &mut y.management) {
                *y = crate::net::SwitchManagement {
                    port: std::mem::take(&mut y.port),
                    inactive_rules: std::mem::take(&mut y.inactive_rules),
                    cold_start: y.cold_start,
                    ..x.clone()
                };
            }
        }
        for (p, q) in a.ports.iter().zip(b.ports.iter_mut()) {
            q.pcp_to_queue = p.pcp_to_queue;
            q.queue_capacity_b = p.queue_capacity_b;
            q.max_frames = p.max_frames;
            q.link_speed_bps = p.link_speed_bps;
        }
    }
    for (a, b) in from.links.iter().zip(to.links.iter_mut()) {
        b.propagation_delay_s = a.propagation_delay_s;
        b.delay_asymmetry_s = a.delay_asymmetry_s;
        b.bit_error_rate = a.bit_error_rate;
        b.speed_bps = a.speed_bps;
    }
    to.sim.duration_s = from.sim.duration_s;
    to.warnings.clone_from(&from.warnings);
    to.code_defaults.clone_from(&from.code_defaults);
    to.findings.clone_from(&from.findings);
}

/// Where two specs differ in something a run cannot change (for the error message).
pub(crate) fn first_structural_difference(old: &NetSpec, new: &NetSpec) -> String {
    if old.nodes.len() != new.nodes.len() {
        return "the set of nodes".into();
    }
    for (a, b) in old.nodes.iter().zip(&new.nodes) {
        if a != b {
            return format!("node `{}`", a.name);
        }
    }
    if old.links != new.links {
        return "the links".into();
    }
    for (a, b) in old.streams.iter().zip(&new.streams) {
        if a != b {
            return format!("stream `{}`", a.name);
        }
    }
    if old.streams.len() != new.streams.len() {
        return "the set of streams".into();
    }
    if old.gptp != new.gptp || old.other_domains != new.other_domains {
        return "the gPTP domains".into();
    }
    if old.sim != new.sim {
        return "the simulation settings".into();
    }
    if old.mipi_channels != new.mipi_channels {
        return "the MIPI channels".into();
    }
    if old.pipelines != new.pipelines {
        return "the pipelines".into();
    }
    "the requirements".into()
}

/// The fields of a controller's settings that changed, with their new values.
fn management_changes(
    old: &crate::net::SwitchManagement,
    new: &crate::net::SwitchManagement,
) -> String {
    let fields = |m| match serde_json::to_value(m) {
        Ok(serde_json::Value::Object(fields)) => fields,
        _ => Default::default(),
    };
    let (old, new) = (fields(old), fields(new));
    let names: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    names
        .into_iter()
        .filter(|&name| old.get(name) != new.get(name))
        .map(|name| match new.get(name) {
            Some(v) => format!("{name} = {v}"),
            None => format!("{name} = none"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

impl NetSim {
    /// Give node `ni`'s clock `clk` (`0` = main clock, `1..` = `other_clocks`) the exact drift
    /// `d`, or restore its initial sampled drift when `d` is `None`. Returns the change-log line.
    fn set_clock_drift(&mut self, ni: usize, clk: usize, d: Option<f64>) -> String {
        let now = self.now_ns;
        let n = &mut self.nodes[ni];
        let target = d.unwrap_or(n.drawn_drifts[clk]);
        let delta = target - n.oscs[clk].drift_ppm;
        n.add_drift(now, clk, delta);
        n.oscs[clk].drift_ppm = target;
        let cname = self.spec.nodes[ni].clock_name(clk);
        match d {
            Some(d) => format!(
                "{}.{}.{cname}.driftPpm = {d}",
                self.spec.system, self.spec.nodes[ni].name
            ),
            None => format!(
                "{}.{}.{cname}.driftPpm = none ({target} ppm)",
                self.spec.system, self.spec.nodes[ni].name
            ),
        }
    }

    /// Take the values of `new` that may change during a run: link propagation delay,
    /// asymmetry, bit error rate and speed; port queue maps and capacities; NIC shapers; bridge
    /// shared buffers and fabric latency; exact clock drift; the run's duration. Anything else
    /// (topology, streams, gPTP settings) is refused. Returns what changed.
    pub fn apply_spec(&mut self, new: &NetSpec) -> Result<Vec<String>, String> {
        let mut probe = new.clone();
        copy_live_fields(&self.spec, &mut probe);
        if probe != self.spec {
            return Err(format!(
                "{} cannot change during a run (t = {} s)",
                first_structural_difference(&self.spec, &probe),
                self.now_s()
            ));
        }
        if s_to_ns(new.sim.duration_s) < self.now_ns {
            return Err(format!(
                "sim.duration = {} s is before the time the run has reached ({} s)",
                new.sim.duration_s,
                self.now_s()
            ));
        }
        for node in &new.nodes {
            mcu::validate(node)?;
            super::classify::validate_queue_maps(node)?;
        }
        let now = self.now_ns;
        let sys = self.spec.system.clone();
        let mut out = Vec::new();
        let old = std::mem::replace(&mut self.spec, new.clone());
        let mut kick = Vec::new();

        for (ni, (a, b)) in old.nodes.iter().zip(&new.nodes).enumerate() {
            let path = format!("{sys}.{}", b.name);
            if a.egress_shaper != b.egress_shaper && b.bridge.is_none() {
                for pi in 0..b.ports.len() {
                    let port = self.nodes[ni].port_base + pi;
                    let p = &mut self.ports[port];
                    p.shaper = match (p.shaper.take(), b.egress_shaper) {
                        (_, None) => None,
                        (None, Some(sh)) => Some(ShaperRt {
                            rate_bps: sh.rate_bps,
                            burst_bits: sh.burst_b * 8.0,
                            tokens: sh.burst_b * 8.0,
                            at: now,
                            wake: None,
                        }),
                        (Some(mut rt), Some(sh)) => {
                            rt.refill(now);
                            rt.rate_bps = sh.rate_bps;
                            rt.burst_bits = sh.burst_b * 8.0;
                            rt.tokens = rt.tokens.min(rt.burst_bits);
                            Some(rt)
                        }
                    };
                    kick.push(port);
                }
                out.push(format!("{path}.nic shaper: {:?}", b.egress_shaper));
            }
            if a.clock.drift_ppm != b.clock.drift_ppm {
                out.push(self.set_clock_drift(ni, 0, b.clock.drift_ppm));
            }
            for (k, (ac, bc)) in a.other_clocks.iter().zip(&b.other_clocks).enumerate() {
                if ac.clock.drift_ppm != bc.clock.drift_ppm {
                    out.push(self.set_clock_drift(ni, k + 1, bc.clock.drift_ppm));
                }
            }
            if let (Some(x), Some(y)) = (&a.bridge, &b.bridge) {
                if x.shared_buffer_b != y.shared_buffer_b {
                    self.nodes[ni].shared_cap = y.shared_buffer_b.map(|v| v as u64);
                    out.push(format!("{path}.sharedBuffer = {:?} B", y.shared_buffer_b));
                }
                if x.fabric_latency != y.fabric_latency {
                    out.push(format!("{path}.fabricLatency = {:?}", y.fabric_latency));
                }
                self.nodes[ni].bridge = Some(y.clone());
                if let (Some(old), Some(new)) = (&x.management, &y.management) {
                    if old != new {
                        self.mcu_edited(ni, old);
                        out.push(format!(
                            "{path}.management: {}",
                            management_changes(old, new)
                        ));
                    }
                }
            }
            for (pi, (p, q)) in a.ports.iter().zip(&b.ports).enumerate() {
                let rt = &mut self.ports[self.nodes[ni].port_base + pi];
                if p.pcp_to_queue != q.pcp_to_queue {
                    rt.pcp_to_queue = q.queue_map();
                    out.push(format!(
                        "{path}.{}.pcpToQueue = {:?}",
                        q.name,
                        q.queue_map()
                    ));
                }
                if p.queue_capacity_b != q.queue_capacity_b {
                    for (k, c) in q.queue_capacity_b.iter().enumerate() {
                        rt.cap_b[k] = c.map(|v| v as u64);
                    }
                    out.push(format!(
                        "{path}.{}.queues.capacity = {:?} B",
                        q.name, q.queue_capacity_b[0]
                    ));
                }
                if p.max_frames != q.max_frames {
                    rt.max_frames = q.max_frames;
                    out.push(format!(
                        "{path}.{}.queues.maxFrames = {:?}",
                        q.name, q.max_frames
                    ));
                }
                if p.link_speed_bps != q.link_speed_bps && rt.peer.is_none() {
                    rt.speed_bps = q.link_speed_bps;
                    out.push(format!(
                        "{path}.{}.linkSpeed = {} bit/s",
                        q.name, q.link_speed_bps
                    ));
                }
            }
        }
        for (a, b) in old.links.iter().zip(&new.links) {
            if a == b {
                continue;
            }
            let pa = self.nodes[b.a.0].port_base + b.a.1;
            let pb = self.nodes[b.b.0].port_base + b.b.1;
            for (x, sign) in [(pa, 1.0), (pb, -1.0)] {
                let p = &mut self.ports[x];
                p.prop_ns = s_to_ns(b.propagation_delay_s + sign * b.delay_asymmetry_s / 2.0);
                p.ber = b.bit_error_rate;
                p.speed_bps = b.speed_bps;
            }
            out.push(format!(
                "{sys}.{}: propagationDelay {} s, delayAsymmetry {} s, bitErrorRate {}, speed {} bit/s",
                b.name, b.propagation_delay_s, b.delay_asymmetry_s, b.bit_error_rate, b.speed_bps
            ));
        }
        if old.sim.duration_s != new.sim.duration_s {
            self.duration_ns = s_to_ns(new.sim.duration_s);
            out.push(format!("{sys}.sim.duration = {} s", new.sim.duration_s));
        }
        // A NIC whose shaper changed re-decides at once (its wake-up was for the old rate).
        if let Some(q) = self.queue.as_mut() {
            for port in kick {
                q.schedule(SimTimeNs(now), Ev::ShaperReady { port: port as u32 });
            }
        }
        Ok(out)
    }
}
