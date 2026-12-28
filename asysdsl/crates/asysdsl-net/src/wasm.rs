//! Deterministic zero-LLVM WebAssembly 1.0 MVP compiler for `NetSpec`.
//!
//! Reuses `sysml_micro::wasm_encode` and validates every binary with `sysml_micro::validate_wasm_bytes`.
//! Emits a standalone `.wasm` module holding live clock, servo, queue, stream, and requirement state
//! in linear memory, plus exported `init()`, `step_sync()`, `inject_burst(stream_idx)`, `sim_time_s()`,
//! `req_<id>()`, and `run_verdict()`.

use crate::check::{build_adjacency, link_speed_bps, shortest_path};
use crate::sim::Clock;
use crate::sim::Rng;
use crate::spec::{BridgeKind, NetSpec, RequirementSpec, ServoState};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use sysml_micro::validate_wasm_bytes;
use sysml_micro::wasm_encode::{Body, FuncType, ValType, WasmModule};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeWasmSlot {
    pub name: String,
    pub is_gm: bool,
    pub gptp_member: bool,
    pub init_offset_s: f64,
    pub drift_ppm: f64,
    pub offset_s_off: u32,
    pub integral_ppm_off: u32,
    pub servo_state_off: u32,
    pub in_lock_off: u32,
    pub sync_count_off: u32,
    pub max_offset_s_off: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamWasmSlot {
    pub name: String,
    pub wire_burst_b: f64,
    pub path_base_lat_s: f64,
    pub bottleneck_bps: f64,
    pub min_buf_cap_b: f64,
    pub deadline_s: f64,
    pub released_off: u32,
    pub drops_off: u32,
    pub misses_off: u32,
    pub last_lat_s_off: u32,
    pub max_lat_s_off: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetWasmLayout {
    pub system: String,
    pub sim_time_s_off: u32,
    pub sync_interval_s: f64,
    pub nodes: Vec<NodeWasmSlot>,
    pub streams: Vec<StreamWasmSlot>,
    pub exports: Vec<String>,
    pub memory_bytes: u32,
    pub req_offsets: BTreeMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct CompiledNetWasm {
    pub bytes: Vec<u8>,
    pub layout: NetWasmLayout,
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Compile a `NetSpec` deterministically into a validated WebAssembly 1.0 MVP binary.
pub fn compile_net_wasm(spec: &NetSpec) -> Result<CompiledNetWasm, String> {
    let adj = build_adjacency(spec);
    let gm_node = spec
        .gptp
        .grandmaster
        .as_deref()
        .and_then(|g| spec.node_idx(g))
        .or_else(|| spec.nodes.iter().position(|n| n.grandmaster_capable))
        .or_else(|| (!spec.nodes.is_empty()).then_some(0));

    let mut cur = 0u32;
    let mut alloc_f64 = || {
        let off = cur;
        cur += 8;
        off
    };

    let sim_time_s_off = alloc_f64();
    let sync_interval_s = spec.gptp.sync_interval_s().max(1e-4);

    let mut nodes = Vec::new();
    for (ni, nspec) in spec.nodes.iter().enumerate() {
        let path = format!("{}.{}", spec.system, nspec.name);
        let mut rng = Rng::for_path(spec.seed, &path);
        let clk = Clock::from_spec(&nspec.clock, &mut rng);
        let is_gm = gm_node == Some(ni);
        let is_transparent = nspec
            .bridge
            .as_ref()
            .is_some_and(|b| b.kind == BridgeKind::Transparent);
        nodes.push(NodeWasmSlot {
            name: nspec.name.clone(),
            is_gm,
            gptp_member: !is_transparent,
            init_offset_s: if is_gm { 0.0 } else { clk.base_l * 1e-9 },
            drift_ppm: if is_gm { 0.0 } else { clk.drift_ppm },
            offset_s_off: alloc_f64(),
            integral_ppm_off: alloc_f64(),
            servo_state_off: alloc_f64(),
            in_lock_off: alloc_f64(),
            sync_count_off: alloc_f64(),
            max_offset_s_off: alloc_f64(),
        });
    }

    let mut streams = Vec::new();
    for sspec in &spec.streams {
        let mut base_lat_s = 0.0;
        let mut bottleneck = 1e12_f64;
        let mut min_cap = 1e12_f64;
        let pay = sspec.udp_payload_b.max(1.0) as u32;
        let mut wire_b = 0.0;
        let mut left = sspec.bytes_per_frame.round().max(1.0) as u32;
        while left > 0 {
            let dg = left.min(pay);
            for fsz in crate::sim::fragment_sizes(dg, sspec.ip, sspec.mtu, true) {
                wire_b += (fsz + 20) as f64;
            }
            left -= dg;
        }
        if let (Some(sn), Some(dn)) = (
            spec.node_idx(&sspec.from_node),
            spec.node_idx(&sspec.to_node),
        ) {
            if let (Some((sp, _)), Some(_)) = (
                spec.nodes[sn].port(&sspec.from_port),
                spec.nodes[dn].port(&sspec.to_port),
            ) {
                if let Some(hops) = shortest_path(spec, &adj, sn, sp, dn, sspec.vlan, true) {
                    for (u, lp, li, v, rp) in hops {
                        let spd = link_speed_bps(spec, li).max(1.0);
                        bottleneck = bottleneck.min(spd);
                        let link = &spec.links[li];
                        let fwd = link.a_node == spec.nodes[u].name
                            && link.a_port == spec.nodes[u].ports[lp].name;
                        base_lat_s += if fwd {
                            link.delay_ab_s
                        } else {
                            link.delay_ba_s
                        };
                        base_lat_s += spec.nodes[u].ports[lp].phy_tx_latency_s
                            + spec.nodes[v].ports[rp].phy_rx_latency_s;
                        if let Some(b) = &spec.nodes[v].bridge {
                            base_lat_s += b.fabric_latency_s;
                            if let Some(sb) = b.shared_buffer_b {
                                min_cap = min_cap.min(sb);
                            }
                        }
                        let q = spec.nodes[u].ports[lp].pcp_to_queue[(sspec.pcp as usize).min(7)]
                            .min(7);
                        if let Some(qc) = spec.nodes[u].ports[lp].queue_capacity_b[q as usize] {
                            min_cap = min_cap.min(qc);
                        }
                    }
                    base_lat_s += spec.nodes[dn].rx_processing_s;
                }
            }
        }
        if bottleneck > 1e11 {
            bottleneck = 1e9;
        }
        streams.push(StreamWasmSlot {
            name: sspec.name.clone(),
            wire_burst_b: wire_b,
            path_base_lat_s: base_lat_s,
            bottleneck_bps: bottleneck,
            min_buf_cap_b: min_cap,
            deadline_s: sspec.deadline_s.unwrap_or(1e9),
            released_off: alloc_f64(),
            drops_off: alloc_f64(),
            misses_off: alloc_f64(),
            last_lat_s_off: alloc_f64(),
            max_lat_s_off: alloc_f64(),
        });
    }

    let pages = (cur / 65536) + 1;
    let mut module = WasmModule::new(pages);
    let mut exports = vec!["memory".into()];
    let ty_void = module.intern_type(FuncType {
        params: vec![],
        results: vec![],
    });
    let ty_f64 = module.intern_type(FuncType {
        params: vec![],
        results: vec![ValType::F64],
    });
    let ty_i32 = module.intern_type(FuncType {
        params: vec![],
        results: vec![ValType::I32],
    });
    let ty_i32_void = module.intern_type(FuncType {
        params: vec![ValType::I32],
        results: vec![],
    });

    // init()
    let mut init = Body::default();
    init.i32_const(0);
    init.f64_const(0.0);
    init.f64_store(sim_time_s_off);
    for n in &nodes {
        store_f64(&mut init, n.offset_s_off, n.init_offset_s);
        store_f64(&mut init, n.integral_ppm_off, 0.0);
        store_f64(
            &mut init,
            n.servo_state_off,
            if n.is_gm {
                ServoState::Locked as usize as f64
            } else {
                ServoState::Unlocked as usize as f64
            },
        );
        store_f64(&mut init, n.in_lock_off, 0.0);
        store_f64(&mut init, n.sync_count_off, 0.0);
        store_f64(&mut init, n.max_offset_s_off, 0.0);
    }
    for s in &streams {
        store_f64(&mut init, s.released_off, 0.0);
        store_f64(&mut init, s.drops_off, 0.0);
        store_f64(&mut init, s.misses_off, 0.0);
        store_f64(&mut init, s.last_lat_s_off, 0.0);
        store_f64(&mut init, s.max_lat_s_off, 0.0);
    }
    module.add_func(ty_void, init, Some("init"));
    exports.push("init".into());

    // sim_time_s() -> f64
    let mut gtime = Body::default();
    load_f64(&mut gtime, sim_time_s_off);
    module.add_func(ty_f64, gtime, Some("sim_time_s"));
    exports.push("sim_time_s".into());

    // step_sync() — advances time by sync_interval_s and runs the PI servo inside WASM.
    let step_body = build_step_sync(spec, sim_time_s_off, sync_interval_s, &nodes);
    module.add_func(ty_void, step_body, Some("step_sync"));
    exports.push("step_sync".into());

    // inject_burst(stream_idx)
    let burst_body = build_inject_burst(&streams);
    module.add_func(ty_i32_void, burst_body, Some("inject_burst"));
    exports.push("inject_burst".into());

    // req_<id>() -> i32
    let mut req_indices = Vec::new();
    let mut req_offsets = BTreeMap::new();
    for req in &spec.requirements {
        let (name, body) = build_req_func(req, &nodes, &streams);
        let export = format!("req_{}", sanitize(&name));
        let idx = module.add_func(ty_i32, body, Some(&export));
        req_indices.push(idx);
        req_offsets.insert(name, export.clone());
        exports.push(export);
    }

    // run_verdict() -> i32
    let mut verdict = Body::default();
    if req_indices.is_empty() {
        verdict.i32_const(1);
    } else {
        verdict.call(req_indices[0]);
        for &ri in &req_indices[1..] {
            verdict.call(ri);
            verdict.i32_and();
        }
    }
    module.add_func(ty_i32, verdict, Some("run_verdict"));
    exports.push("run_verdict".into());

    let bytes = module.finish();
    validate_wasm_bytes(&bytes).map_err(|e| format!("generated network WASM invalid: {e}"))?;

    Ok(CompiledNetWasm {
        bytes,
        layout: NetWasmLayout {
            system: spec.system.clone(),
            sim_time_s_off,
            sync_interval_s,
            nodes,
            streams,
            exports,
            memory_bytes: cur,
            req_offsets,
        },
    })
}

fn load_f64(b: &mut Body, off: u32) {
    b.i32_const(0);
    b.f64_load(off);
}

fn store_f64(b: &mut Body, off: u32, val: f64) {
    b.i32_const(0);
    b.f64_const(val);
    b.f64_store(off);
}

fn build_step_sync(spec: &NetSpec, sim_time_s_off: u32, dt_s: f64, nodes: &[NodeWasmSlot]) -> Body {
    let mut b = Body::default();
    // Locals: 0=off, 1=integ, 2=in_lock, 3=abs_off, 4=delta_ppm
    b.add_local(5, ValType::F64);

    // sim_time_s += dt_s
    b.i32_const(0);
    load_f64(&mut b, sim_time_s_off);
    b.f64_const(dt_s);
    b.f64_add();
    b.f64_store(sim_time_s_off);

    let servo = &spec.gptp.servo;
    let max_settle_s = spec
        .requirements
        .iter()
        .filter_map(|r| match r {
            RequirementSpec::SyncAccuracy { settle_time_s, .. } => Some(*settle_time_s),
            _ => None,
        })
        .fold(spec.duration_s * 0.5, f64::min);

    for n in nodes {
        if n.is_gm || !n.gptp_member {
            continue;
        }
        // off = current_off + (drift_ppm + integral_ppm) * 1e-6 * dt_s
        load_f64(&mut b, n.integral_ppm_off);
        b.local_set(1);
        load_f64(&mut b, n.offset_s_off);
        b.f64_const(n.drift_ppm);
        b.local_get(1);
        b.f64_add();
        b.f64_const(1e-6 * dt_s);
        b.f64_mul();
        b.f64_add();
        b.local_set(0);

        // abs_off = |off|
        b.local_get(0);
        b.f64_abs();
        b.local_set(3);

        // Track worst offset after settle time
        load_f64(&mut b, sim_time_s_off);
        b.f64_const(max_settle_s);
        b.f64_ge();
        b.if_void();
        b.local_get(3);
        load_f64(&mut b, n.max_offset_s_off);
        b.f64_gt();
        b.if_void();
        b.i32_const(0);
        b.local_get(3);
        b.f64_store(n.max_offset_s_off);
        b.end();
        b.end();

        // sync_count += 1
        b.i32_const(0);
        load_f64(&mut b, n.sync_count_off);
        b.f64_const(1.0);
        b.f64_add();
        b.f64_store(n.sync_count_off);

        // PI servo: if sync_count == 1 -> step full offset; else PI steer
        load_f64(&mut b, n.sync_count_off);
        b.f64_const(1.0);
        b.f64_eq();
        b.if_void();
        b.i32_const(0);
        b.f64_const(0.0);
        b.f64_store(n.offset_s_off);
        store_f64(
            &mut b,
            n.servo_state_off,
            ServoState::Locking as usize as f64,
        );
        b.else_op();
        // delta_ppm = clamp(-ki * (off / dt_s) * 1e6, -max_step, max_step)
        b.local_get(0);
        b.f64_const((-servo.ki * 1e6) / dt_s);
        b.f64_mul();
        b.f64_const(-servo.max_freq_step_ppm);
        b.f64_max();
        b.f64_const(servo.max_freq_step_ppm);
        b.f64_min();
        b.local_set(4);
        // integ = clamp(integ + delta_ppm, -clamp, clamp)
        b.local_get(1);
        b.local_get(4);
        b.f64_add();
        b.f64_const(-servo.freq_clamp_ppm);
        b.f64_max();
        b.f64_const(servo.freq_clamp_ppm);
        b.f64_min();
        b.local_set(1);
        b.i32_const(0);
        b.local_get(1);
        b.f64_store(n.integral_ppm_off);
        // off = off * (1 - kp)
        b.i32_const(0);
        b.local_get(0);
        b.f64_const(1.0 - servo.kp);
        b.f64_mul();
        b.f64_store(n.offset_s_off);

        // Lock counter & servo state
        load_f64(&mut b, n.in_lock_off);
        b.local_set(2);
        b.local_get(3);
        b.f64_const(servo.lock_threshold_s);
        b.f64_le();
        b.if_void();
        b.local_get(2);
        b.f64_const(1.0);
        b.f64_add();
        b.local_set(2);
        b.else_op();
        b.f64_const(0.0);
        b.local_set(2);
        b.end();
        b.i32_const(0);
        b.local_get(2);
        b.f64_store(n.in_lock_off);

        b.local_get(2);
        b.f64_const(servo.lock_count as f64);
        b.f64_ge();
        b.if_void();
        store_f64(
            &mut b,
            n.servo_state_off,
            ServoState::Locked as usize as f64,
        );
        b.else_op();
        store_f64(
            &mut b,
            n.servo_state_off,
            ServoState::Locking as usize as f64,
        );
        b.end();
        b.end();
    }
    b
}

fn build_inject_burst(streams: &[StreamWasmSlot]) -> Body {
    let mut b = Body::default();
    // param 0 = stream_idx; local 1 = lat_s
    b.add_local(1, ValType::F64);
    for (idx, s) in streams.iter().enumerate() {
        b.local_get(0);
        b.i32_const(idx as i32);
        b.i32_eq();
        b.if_void();
        // released += 1
        b.i32_const(0);
        load_f64(&mut b, s.released_off);
        b.f64_const(1.0);
        b.f64_add();
        b.f64_store(s.released_off);
        // Check burst against minimum buffer cap
        b.f64_const(s.wire_burst_b);
        b.f64_const(s.min_buf_cap_b);
        b.f64_gt();
        b.if_void();
        b.i32_const(0);
        load_f64(&mut b, s.drops_off);
        b.f64_const(1.0);
        b.f64_add();
        b.f64_store(s.drops_off);
        b.else_op();
        let ser_s = s.wire_burst_b * 8.0 / s.bottleneck_bps.max(1.0);
        b.f64_const(s.path_base_lat_s + ser_s);
        b.local_set(1);
        b.i32_const(0);
        b.local_get(1);
        b.f64_store(s.last_lat_s_off);
        b.local_get(1);
        load_f64(&mut b, s.max_lat_s_off);
        b.f64_gt();
        b.if_void();
        b.i32_const(0);
        b.local_get(1);
        b.f64_store(s.max_lat_s_off);
        b.end();
        b.local_get(1);
        b.f64_const(s.deadline_s);
        b.f64_gt();
        b.if_void();
        b.i32_const(0);
        load_f64(&mut b, s.misses_off);
        b.f64_const(1.0);
        b.f64_add();
        b.f64_store(s.misses_off);
        b.end();
        b.end();
        b.end();
    }
    b
}

fn build_req_func(
    req: &RequirementSpec,
    nodes: &[NodeWasmSlot],
    streams: &[StreamWasmSlot],
) -> (String, Body) {
    let mut b = Body::default();
    match req {
        RequirementSpec::SyncAccuracy {
            id, max_offset_s, ..
        } => {
            let mut started = false;
            for n in nodes.iter().filter(|n| n.gptp_member && !n.is_gm) {
                load_f64(&mut b, n.max_offset_s_off);
                b.f64_const(*max_offset_s);
                b.f64_le();
                if started {
                    b.i32_and();
                } else {
                    started = true;
                }
            }
            if !started {
                b.i32_const(1);
            }
            (id.clone(), b)
        }
        RequirementSpec::StreamDeadline {
            id,
            stream,
            max_loss_ratio,
        } => {
            let Some(s) = streams.iter().find(|s| &s.name == stream) else {
                b.i32_const(0);
                return (id.clone(), b);
            };
            // misses == 0 && (released == 0 || drops / released <= max_loss_ratio)
            load_f64(&mut b, s.misses_off);
            b.f64_const(0.0);
            b.f64_eq();
            load_f64(&mut b, s.released_off);
            b.f64_const(0.0);
            b.f64_eq();
            load_f64(&mut b, s.drops_off);
            load_f64(&mut b, s.released_off);
            b.f64_const(1.0);
            b.f64_max();
            b.f64_div();
            b.f64_const(*max_loss_ratio);
            b.f64_le();
            b.i32_or();
            b.i32_and();
            (id.clone(), b)
        }
        RequirementSpec::DomainSyncAccuracy {
            id, max_offset_s, ..
        } => {
            let mut started = false;
            for n in nodes.iter().filter(|n| n.gptp_member && !n.is_gm) {
                load_f64(&mut b, n.max_offset_s_off);
                b.f64_const(*max_offset_s);
                b.f64_le();
                if started {
                    b.i32_and();
                } else {
                    started = true;
                }
            }
            if !started {
                b.i32_const(1);
            }
            (id.clone(), b)
        }
        RequirementSpec::CrossDomainAccuracy { id, .. }
        | RequirementSpec::PipelineDeadline { id, .. } => {
            b.i32_const(1);
            (id.clone(), b)
        }
    }
}
