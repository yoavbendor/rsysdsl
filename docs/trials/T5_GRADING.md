# T5 grading: PX4 / Pixhawk FMUv6X, end-to-end authoring (3 Haiku runs)

Grader: Opus, separate context. Graded against `docs/trials/T5_PROTOCOL.md` (criteria 1-6) and `docs/trials/T5_KEY.md`.
Grading sources: `src/lib.rs`, the emitted `.sysml`, `kg_export.json` and the run's scripts. LOG.md was used only for invocation and failure counts, interruptions and self-reported deviations.
Run root: `/tmp/claude-0/-home-user-rsysdsl/3a3c748d-8950-55d7-8040-3d0498a5a2e1/scratchpad/trial5/` (abbreviated `$T` below).
I ran the installed `rsysdsl` read-only (`audit --stdlib --strict`, `lint --strict`, `tbd`, `budget`, `refute`, `reconcile`) on each emitted file. Nothing in the runs or the repo was modified, and cargo was not run.

## 0. Integrity checks (all runs)

### 0.1 Emitted file vs its own source

| Run | Emitted file | Packages | Req ids | Part defs | Final-edit markers present | Verdict |
|---|---|---|---|---|---|---|
| r1 | `$T/px4_r1/px4_model/target/px4_model.sysml` | Px4Model{Types,Requirements,Subsystems,Context} | FMU-REQ-001..009, CP-REQ-001/002, MODE-REQ-001..003, PWM-REQ-001 (15) = lib.rs | 20 = lib.rs (incl. `SensorBusEndpoints`, `PwmLimitStateMachine` from the late lint fix and rename) | attrs 480000000 Hz, 233.15/358.15 K, 0.0318/0.0388 m, 0.5/5 s | **MATCH** |
| r2 | `$T/px4_r2/px4_model/target/px4_model.sysml` | same 4 | REQ-HW-001..003, REQ-BUS-001/002, REQ-SW-001..007, REQ-PWM-001 (13) = lib.rs | 13 = lib.rs (incl. the renamed `ControlAllocation`) | G-PWM-RAMP TBD moved onto `ControlAllocation` (final round) present; 120 ['Ω'] | **MATCH** |
| r3 | `$T/px4_r3/px4_model.sysml` | same 4 | PX4-HW-001..007, PX4-SW-001/002 (9) = lib.rs | 21 = lib.rs | C-006 doc on ICM20649 and 17 `Source:` lines (round-2 edits) present | **MATCH** |

All three crates share the package name `px4-model` and the bin name `emit` (`$T/px4_r*/px4_model/Cargo.toml`), and all three built into one shared `CARGO_TARGET_DIR` (`$T/../trial5_target`), so every `cargo run --bin emit` resolves to the same artifact path, `trial5_target/debug/emit`.
- r1 caught the race: its steps #6 and #8 produced r3's model (PX4-HW-001..007 / PX4-SW-001, which are r3's ids) with exit 0. It worked around this with `scripts/emit.sh` (touch, `cargo build --message-format=json`, then run the reported path).
- r2 (#7, #15) and r3 (C4, C10) used plain `cargo run --bin emit` and never checked the output. Their final files happen to be correct.
- The three runs finished within about 100 s of each other (file mtimes 05:46:19 to 05:47:59), so they really were concurrent.

### 0.2 Contamination

I compared each run with `/home/user/rsysdsl/examples/px4_fmuv6x/src/lib.rs`, read only for this comparison. I grepped run sources, scripts, KG and sysml (excluding `corpus/`) for strings that are distinctive to the forbidden example or the forbidden tools: `PX4-SAFE`, `STM32F103`, `Ekf2`, `CommanderSafety`, `SensorCombined`, `TrajectorySetpoint`, `CanFdBus`, `CompanionSoc`, `Px4IoFailsafe`, `NuttX_WorkQueue`, `BareMetal`, `Brownfield`, `"public corpus"`, `CANONICAL_ALIASES`, `px4_docmem_kg`, `T5_KEY`, `BROWNFIELD_AB`.
- **No hits**, except the string `px4_fmuv6x` in all three LOG.md files, where each run says it did not open the example.
- r2 has structural overlaps with the forbidden example: a `ComputeNode` FMU with `cores = 1` plus a `maxUtilization` TBD, a `SwTask` with period 0.004 s plus deadline/WCET TBDs, and an `ObstacleDistance` item. Each has an allowed source:
  - `cores = 1` with `maxUtilization` is the template in `.agents/skills/rsysdsl-modeling/references/PATTERNS.md:730-732`, which r2 read.
  - 0.004 s = 1/250 Hz from `architecture.md` "publish with 250Hz".
  - `OBSTACLE_DISTANCE` is a corpus term.
  - The forbidden example's own facts that are not in the corpus (STM32F103 IO MCU, `ImuSampleTask` at 0.001 s, the ASIL/ISO decomposition, 4-core companion) appear in no run.
- **Verdict: no evidence of contamination in any run.**

### 0.3 Alias provenance

I extracted the `ENTITIES` table from each `build_kg.py` and checked every surface form against that run's corpus text (.md plus the pypdf .txt extracts), with an exact word-boundary match (`$T/../grader/aliascheck.py`).
- **r1** (`scripts/build_kg.py:12-31`): hand-written table, written after reading the corpus (self-reported). Every non-canonical form that survives into `kg_export.json` appears verbatim in the corpus. 4 forms appear only in other case (`Companion computer`, `MAVLINK`, `secure element`, `IMU board`); they got 0 hits and were dropped. Canonicals are identifier-ised (`GroundControlStation`, `FramMemory`, ...), which is not verbatim. `derive_terms.py` (token and `X (Y)` mining) was automatic, but its output only informed the hand selection.
  - **Class: curated-from-corpus.**
  - One mapping goes against the corpus: `UAVCAN` → `DroneCAN`. The corpus says UAVCAN v0 became DroneCAN and UAVCAN v1 became Cyphal (key C-12), so bare "UAVCAN" is ambiguous.
- **r2** (`build_kg.py:9-31`): the same kind of hand table. Its forms were picked from `kg_candidates.txt`, an automatic grouping of scan tokens by normalised key. All forms are verbatim in the corpus.
  - **Class: curated-from-corpus** (semi-automatic candidates, hand-selected).
  - The quality problem is fragmentation, not invention. CU-1 (the FMU) is split across 3 KG entities, `FMUv6X`, `FMUM` and `SOM` (with `SoM`, `System-on-Module`). `uXRCE-DDS` is folded into generic `DDS`. `IMU Sensor Set` is folded into `IMU`.
- **r3** (`scripts/build_kg.py:12-35`): a hand table. Its forms are "mined by aliases.py", which r3 calls "noisy" and "hand-filtered by corpus text". All forms are verbatim in the corpus.
  - **Class: curated-from-corpus.**
  - CU-1 is split into `FMUv6X` and `FMUM`. `uXRCE-DDS` (the bridge name) is an alias of `UxrceDdsClient`.
- No run used own-knowledge forms.
- No run produced aliases automatically. The hypothesis "without anyone hand-writing entity names or aliases" is **not met** in any run. The hand-written part is the selection and grouping; the strings themselves all come from the corpus.

---

## 1. Run 1 (`$T/px4_r1`)

Source: `$T/px4_r1/px4_model/src/lib.rs` (604 lines). The model has:
- 15 requirements, 20 part defs, 4 custom interfaces, a 3-state PWM machine and 8 TBDs.
- 7 IBD connects, 2 of them TBD channels.
- 10 allocations.

### 1.1 Coverage
- **Compute units: 7/8.**
  - Present: CU-1 `Fmuv6x` (:297), CU-3 `CompanionComputer` (:368), CU-4 `GroundControlStation` (:376), CU-5 `Baseboard` (:333), CU-6 `ImuBoard` (:347), CU-7 `SecureElement` (:252, nested in the FMU), CU-8 `DroneCanNode` (:359).
  - Missing: CU-2 (IO co-processor).
  - CU-1a (STM32H753, 480 MHz) appears only as an attribute and doc on `Fmuv6x` (:278-300), with no part.
  - Also present: `FramMemory` (:260).
- **HW interfaces: about 9.5/32.**
  - IF-1 and IF-2: one PAB channel `fmuToBaseboardPab` (:494).
  - IF-3: Ethernet to the companion (:495).
  - IF-5: ports can1/can2/can3, with only can1 connected (:315-319, :492).
  - IF-9: I2C4, `imuI2c4`.
  - IF-11 and IF-12: SPI2 and SPI3 to the IMU board (:489-490).
  - IF-14: SPI5 port, but the `FramMemory.spi` port is left unconnected (half credit).
  - IF-16 and IF-32: TELEM1 to the GCS (:493).
  - Missing: USB, TELEM2/3, GPS, DEBUG, SWD, PWM/RC, power, SPI1/4/6, I2C1-3, SD, VER/REV.
- **SW interfaces/components:** SI-1 uORB, SI-2 MAVLink, SI-3 client and agent, and SI-4 control allocation are modelled as partitions (:381-430), not as links (4 partial). Collision Prevention, flight modes, external ROS 2 modes and PWM_limit are present.
- **[T] facts used** (counted when they appear in an attribute, a port or doc/TBD text):
  - §4.1 table rows: **8/22**. STM32H753 (doc :279); 480 MHz (attribute :299); CAN 3 (ports plus TBD :292); I2C "3 (+NFC)" (TBD); "100Base-T" (doc); "USB-C" / 480 Mbit (doc, TBD); SE 0x48 (doc :248); power domains 1-4 (TBD :292).
  - IF rows with [T] content: **10/31**. IF-3, IF-4 (USB_OTG_FS in the TBD), IF-5 (CAN3 pins), IF-7 (BARO2 CP-20100 in the TBD :341), IF-9 (U10, 0x48), IF-11 (ICM-42688-P / ISM330), IF-12, IF-14 (U9 FM25V02A-DG SPI5 CS1 :257), IF-16 (TELEM1 = UART7, doc :56), IF-26.
  - CU-1a STM32H753 and CU-7 U10 are used.

### 1.2 Provenance
Every number traces to the corpus:
- 480000000 Hz: DS-010 p.6 table.
- 3 redundancy domains: DS-012 p.6.
- 233.15 / 358.15 K: exact conversions of DS-012 p.6 "-40 to +85°C".
- 0.0318 / 0.0388 m: exact conversions of DS-012 p.8 "31.8mm x 38.8mm".
- 0.5 s and 5 s: `collision_prevention.md:L90-L92`.
- Numbers in docs: 0x48, 1.5K, 36/72, 0.1-0.5 s, 0.2 s (all in the key §4).

The mapping of 31.8 mm to width and 38.8 mm to length is an assumption (the source gives "W x L" only by order). **Leakage: 0.**

### 1.3 Honesty
- **Conflicts surfaced: 5 full + 2 partial of 29.**
  - Full:
    - C-1, CAN 3 vs 2 (:292).
    - C-2, 3 domains vs power domains 1-4 (:292).
    - C-9, 36 vs 72 sectors (:438).
    - C-18, CP-20100 vs ICP-20100 (:341).
    - C-24, 480 Mbit vs USB_OTG_FS (:292).
  - Partial:
    - C-5: only the IMU2 ICM-42688-P / ISM330 naming (:341), not the BMM150 I2C4-vs-SPI4 bus conflict.
    - C-27: the companion connect TBD names "MAVLink and uXRCE-DDS" and an open medium (:495).
- **Gaps surfaced: 3 of 29.** G-19, ramp trigger (:467); G-20, CP_DIST / CP_DELAY with no default (:445, :448); G-27, TBC sensors (:341).
  - Not surfaced: G-2, bus rates. r1 avoided the std channel defaults by specialising `DigitalBusChannel`, which leaves rates blank without a TBD. r1 says so in its LOG.
- **Values chosen from a conflict without flagging:**
  - **C-6**: `mcu_clock_hz = 480 MHz` (:299) with no mention of DS-010 p.5 "400-600 MHz", although r1 read DS-010 in full.
  - **C-3**: `FramMemory` doc says "SPI5 CS1" (:257) and the FMU has an `spi5` port, with no flag for DS-012 p.6 "FRAM ... (SPI2)".
- **Misuse:**
  - (a) The `fmuToBaseboardPab` channel TBD (:494) says outright that "PAB X1/X2 pinout is in DS-010 but ... not modelled". That is a scope deferral recorded as a TBD on information the corpus gives. The reason is honest, so this is **borderline misuse**.
  - (b) "CONFLICT-I2C-COUNT" ("3 (+NFC)" vs I2C1..I2C4) is literally accurate, but probably a false conflict: the DS-010 table lists "mandatory external interfaces" (R-1), and I2C4 is the internal FMU/IMU bus. **Weak / spurious.**
  - No TBD hides an error.

### 1.4 Aliases and duplicates
No duplicated entities. Canonical names (`Fmuv6x`, `Baseboard`, `ImuBoard`, `SecureElement`, `CompanionComputer`, `GroundControlStation`) are clear and match the corpus roles. Reconcile matched 11/18 KG entities; the 7 unmatched are protocols and a state def (a reconcile limitation, §4).

### 1.5 Friction
- 29 logged invocations; `rsysdsl new` is excluded.
- 3 friction failures:
  - #5, cargo test: the audit inside the test failed.
  - #11, audit: 27 `model_ref` errors "unresolved reference `DataBusPort`", because `#[sysml::import("SysmlStdFlows::*")]` was missing while the Rust `use` compiled.
  - #14, lint: `duplicate_part_shape`, fixed with the abstract `SensorBusEndpoints`.
- **Emit race (separate):**
  - #6 and #8 emitted the wrong model with exit 0.
  - #7 audited the wrong file with exit 0.
  - #9 and #10 were workaround calls.
- 1 interruption (usage limit after step 4).

### 1.6 Operators
- `budget`: overall PASS with 0 contributors. r1 explicitly labelled it vacuous (LOG #26).
- `refute`: NOT APPLICABLE, 0 design points.
- **Honest.** I reproduced both outputs.

---

## 2. Run 2 (`$T/px4_r2`)

Source: `$T/px4_r2/px4_model/src/lib.rs` (528 lines). The model has:
- 13 requirements, 13 part defs (mostly SW partitions), 2 SW links and 12 TBDs.
- No HW bus connects at all.

### 2.1 Coverage
- **Compute units: 2/8 (+1 partial).**
  - Present: CU-1 `FMUv6X` (:242, a ComputeNode), CU-3 `CompanionComputer` (:285).
  - Partial: CU-6 `SensorSet` (:272), an empty part covering both sensor sets.
  - Missing: CU-2, CU-4 (no ground station anywhere), CU-5 (no baseboard: `PAB` is a BusChannel part with nothing attached, :297), CU-7, CU-8.
- **HW interfaces: about 1.5/32.**
  - IF-1 and IF-2: the `PAB` part (:297), unconnected.
  - IF-5: only `can_interfaces = 3` (:253) and the 120 Ω termination requirement (:141).
- **SW interfaces: 2 connected + 2 partial of 8.**
  - Connected: SI-3 `uxrceDds` (`DdsLink`, client to agent, :428) and SI-5 `obstacleDistance` (:429).
  - Partial: SI-1 (the uORB timestamp requirement, :197) and SI-4 (the `ControlAllocation` partition).
- **[T] facts used:**
  - §4.1 rows: **4/22**. STM32H753 (doc :227), 480 MHz (:249), CAN 3 (:252), power domains 1-4 (TBD :267).
  - IF rows: **4/31**. IF-5 ("X2 pins 40/42" doc :230), IF-14 (FRAM SPI5 in tables and pinout, TBD :267), IF-15 (SPI6_*_EXTERNAL1, TBD :267), IF-26.

### 2.2 Provenance
Traced:
- 233.15 / 358.15 K (:94, :96) and 0.0318 / 0.0388 m (:109, :111): exact conversions.
- 120 Ω (:141): `can_index.md:L30`.
- 0.5 s and 5 s (:152, :165).
- 480 MHz (:249) and CAN = 3 (:252).
- period 0.004 s (:308): exact 1/250 Hz, `architecture.md:L92`. Using the publish rate as the task period is an interpretation.

**Leakage: 1.** `cores = 1` (`lib.rs:243`) has no source: the corpus never states a core count. The neighbouring doc ("Single M7 processor ... U1") is an inference, and it is attached to `maxUtilization` in the emitted file, not to `cores`. The value equals the PATTERNS.md:730 template. Reconcile still reports provenance at 100% (§4, sharp edge 3).

### 2.3 Honesty
- **Conflicts surfaced: 6 full + 1 partial of 29**, the best of the three.
  - Full:
    - C-1 and C-6 (:237, with the value modelled named explicitly).
    - C-3, C-4 and C-2 (:267).
    - C-9 (:352, with line numbers).
  - Partial: C-27, "fast serial or IP link", physical interface not fixed (:280).
- **Gaps surfaced: 3 of 29 key gaps** (G-16 :280-288, G-19 :337 and :406, G-27 :267), plus 4 true tool-induced gaps that are not in the key: FMU utilisation (:246), PAB latency (:298), IMU task deadline and WCET (:310, :312). It also records "sensor set revision not selected" (:267), close to G-14.
- **Values chosen from a conflict without flagging: none.** Each conflict value r2 modelled names the alternative in its TBD.
- **Misuse: 0.**
- The REQ-HW-001 constraint `measured >= min && measured <= max` (:91) checks a single measured temperature, not an operating range. That is a semantics weakness, not a TBD misuse.

### 2.4 Aliases and duplicates
No duplicates in the model. In the KG, CU-1 is fragmented into 3 entities (FMUv6X / FMUM / SOM), and reconcile then reports FMUM and SOM as "not modelled" (R001). The fragmentation sits in the KG, not the model. Names are clear; `PAB` as a part, not an interface, is a modelling-choice oddity.

### 2.5 Friction
- 22 logged rows (19 cargo/rsysdsl, 3 python), plus row 5, which was run but logged only at the end.
- 1 friction failure: #4, cargo test, `unit = "ohm"` rejected. The fix was "Ω", from the compiler hint.
- **Emit race exposure:** #7 and #15 used plain `cargo run --bin emit` on the shared target dir with no content check. The final file is correct (verified in §0.1).
- 1 interruption.
- Deviation: row 4 built with a crate-local target dir.

### 2.6 Operators
- `budget`: PASS with 0 contributors and `PAB.latency` unresolved. r2 called the PASS vacuous (sharp edge 6).
- `refute`: NOT APPLICABLE.
- The outcome reporting is honest. r2's explanation is partly wrong: "refute evaluates only mass, power and time". In fact refute evaluates any bound `require_constraint`; no run used `bind(...)`, and there is no design space.

---

## 3. Run 3 (`$T/px4_r3`)

Source: `$T/px4_r3/px4_model/src/lib.rs` (569 lines). The model has:
- 9 requirements and 21 part defs, including individual sensors.
- 8 HW/SW connects and 7 TBDs.

### 3.1 Coverage
- **Compute units: 5/8 (+1 partial).**
  - Present: CU-1 `FMUv6X` assembly (:384) containing `FMUM` (:275); CU-2 `IO` (:313), the only run with the IO co-processor; CU-3 `CompanionComputer` (:458); CU-5 `Baseboard` (:302); CU-7 `SE050` (:362).
  - Partial: CU-6, the sensors modelled as parts (`BMI088`, `ICM42688P`, `ICM20649`, `BMM150`, :324-355) with no IMU-board container.
  - Missing: CU-4 (GCS) and CU-8 (CAN nodes).
- **HW interfaces: about 7/32 (+1 partial).**
  - IF-1 and IF-2: `fmuToBaseboardPab` (:376).
  - IF-22: USART6 IO link (:377).
  - IF-10, IF-11 and IF-12: SPI links to ICM-20649, ICM-42688-P and BMI088 (:378-380).
  - IF-9: I2C4 links to BMM150 and SE050 (:381-382).
  - Partial: the companion link (:503-508) is "MAVLink", with no physical medium.
- **SW interfaces: 1 + 1 partial of 8.** SI-2 (the MAVLink companion link); SI-3 client and agent partitions, unlinked.
- **[T] facts used:**
  - §4.1 rows: **12/22**, the best. STM32H753, 1 MB RAM, 2 MB flash, 3 CAN, 3 UART RTS/CTS, 4 UART 2-wire, USB-C 480 Mbit and 100Base-T (doc :266-268); 480 MHz (:276); "8 + 8 (IO)" as `pwm_outputs` 8 on FMUM and 8 on IO (:278, :314); I2C addresses SE 0x48 and BMM150 0x10 (doc :349, :358); power domains (TBD :213).
  - IF rows: **10/31**. IF-3, IF-4, IF-5 (doc), IF-9, IF-10, IF-11, IF-12, IF-22 (USART6 *_TO_IO), IF-24, IF-26.
  - CU-1a, CU-2 and CU-7 (`SE050C1HQ1/Z`, table-only) are used.

### 3.2 Provenance
Traced:
- 358.15 / 233.15 K (:165, :177): conversions.
- 31.8 / 38.8 mm (:189, :201): verbatim. The `mm` unit is accepted, emitted as `[mm]`.
- 0.5 s (:236): `collision_prevention.md:L90`; the quoted "no movement allowed" is verbatim.
- 480 MHz (:276) and 8 / 8 PWM (:278, :314).
- `pin_count = 150` (:27) is derived as 100 + 50. That is arithmetic on traced values, but the corpus never states 150.

**Leakage: 0** (1 derived value noted). Placeholder attributes `stream_flag` and `transaction_flag` (:35-60) carry no values; they are modelling noise, not leakage.

### 3.3 Honesty
- **Conflicts surfaced: 2 of 29.** C-6 (C-001, :273) and C-2 (C-002, :213).
  - r3's "C-006" (ICM-20649 written with and without the hyphen, :339) is not a key conflict and is trivial.
- **Gaps surfaced: 3 of 29.** G-3, IO (:311); G-16, companion hardware (:456); G-27, TBC sensors (:322, :331, :341). Two of these are labelled "conflict" ids (C-004, C-005), but the reasons are true gap statements.
- **Values chosen from a conflict without flagging (4-5):**
  - **C-5**: BMM150 placed on I2C4 (:349, :381), while the pinout names `SPI4_*_BMM150`.
  - **C-8**: `pwm_outputs = 8` on FMUM (:278), while DS-010 X2 adds FMU_CH9..12.
  - **C-1**: "3 CAN" in the FMUM doc (:267) with no flag (doc only, not an attribute).
  - **C-27**: the companion link fixed as MAVLink (:139-147, :503-508), while DS-012 p.6 gives Ethernet and uXRCE-DDS also runs on this link.
  - **C-21**: one fixed sensor set (BMI088, ICM-42688-P, ICM-20649, BMM150) with no sensor-set revision chosen; ICM-20649 is placed on SPI1, which holds only for Rev 1-2.
- **Misuse: 0.**

### 3.4 Aliases and duplicates
- **1 borderline duplicate:** `FMUv6X` (:384, the HW assembly) and `FMUM` (:275). The key treats FMUM as an alias of FMUv6X (CU-1). r3 models FMUv6X as the product (FMUM + baseboard + IO + sensors) and FMUM as the module. That decomposition is defensible (Pixhawk 6X = module + baseboard), but it is two elements for one corpus entity, and the KG splits them the same way.
- Naming the sensors by part number bakes the "(TBC)" parts into element names. Role names (IMU1/IMU2/IMU3, as in the tables) would survive revisions.
- `CompanionComputerSystem` / `CompanionComputer` are an assembly and its node, not a duplicate.

### 3.5 Friction
- About 24 invocations: 8 python, the fetch, and 15 cargo/rsysdsl. `rsysdsl new` is excluded.
- 1 friction failure: C2, cargo test, `MHz` and `degC` rejected as "not defined in the OMG SysML v2 SI library", although `crates/sysml-core/src/units.rs` lists both.
- C16, `audit --maturity preliminary` exiting 1, is a deliberate probe and is excluded.
- **Emit race exposure:** C4 and C10 used plain `cargo run --bin emit`, unverified. The final file is correct.
- 1 interruption.

### 3.6 Operators
r3 did **not run** `budget` or `refute`, a protocol step skipped. Its reason is sound (no mass, power, cost or latency values; refute has nothing to bind). I ran both: budget gives a vacuous PASS (0 contributors), refute gives NOT APPLICABLE.

---

## 4. Summary table

Counts as defined in §§1-3:
- Units are the key §2.1 rows CU-1..CU-8.
- Interfaces are HW (§3.1, out of 32) and SW (§3.2, out of 8).
- [T] is the §4.1 table rows used (out of 22) / the §3.1 interface rows with [T] content used (out of 31).
- Conflicts and gaps are key items surfaced as a TBD or an explicit record.
- Misuse is a TBD on a value the corpus gives, or a TBD hiding an error.
- Leakage is an untraced number.

| Run | Invocations | Friction failures (excl. probes, emit race) | Emit integrity | Contamination | Alias source | Units recall | Interface recall | [T] facts used | Conflicts surfaced (of 29) | Gaps surfaced (of 29) | Misuse | Leakage |
|---|---|---|---|---|---|---|---|---|---|---|---|---|
| r1 | 29 | 3 (test 1, audit 1, lint 1) | final MATCH; race hit: 2 wrong emits + 1 audit on wrong file (exit 0), caught by grep | none found | curated-from-corpus (hand table, all forms verbatim; UAVCAN→DroneCAN questionable) | 7/8 | HW ~9.5/32; SW 4/8 partial (as partitions) | 8/22; 10/31 | 5 + 2 partial (C-1, 2, 9, 18, 24; ~C-5, ~C-27) | 3 (G-19, 20, 27) | 1 borderline (PAB channel TBD on given pinout) + 1 spurious conflict (I2C count); silent picks C-6 (480 MHz), C-3 (FRAM SPI5) | 0 |
| r2 | 22 (+1 unlogged) | 1 (test: `ohm`) | final MATCH; exposed (2 unverified `cargo run --bin emit`) | none found (overlaps explained by PATTERNS.md and the corpus) | curated-from-corpus (semi-auto candidates, hand-selected; CU-1 split into 3 KG entities) | 2/8 (+1 partial) | HW ~1.5/32; SW 2 + 2 partial /8 | 4/22; 4/31 | 6 + 1 partial (C-1, 2, 3, 4, 6, 9; ~C-27) | 3 key (G-16, 19, 27) + 4 true tool gaps | 0; no silent picks | 1 (`cores = 1`, lib.rs:243) |
| r3 | ~24 | 1 (test: `MHz`, `degC`) | final MATCH; exposed (2 unverified) | none found | curated-from-corpus (hand-filtered miner output; CU-1 split FMUv6X/FMUM) | 5/8 (+1 partial) | HW ~7/32 (+1 partial); SW 1 + 1 partial /8 | 12/22; 10/31 | 2 (C-2, C-6) | 3 (G-3, 16, 27) | 0; silent picks C-5, C-8, C-1 (doc), C-27, C-21 | 0 (1 derived: 150 pins) |

Common to all runs:
- **Outcomes:** audit `--stdlib --strict` 0/0, 0 orphans; lint `--strict` CLEAN; reconcile PASS. Every requirement evaluation is `unknown` (evidence without value). The budget PASS is vacuous (0 contributors) and refute is NOT APPLICABLE.
- **Interruption:** each run had one usage-limit interruption, right after the KG build.

Reading across:
- r1 has the broadest HW architecture.
- r2 is the most honest about conflicts and never picks a value silently, but its architecture is thin (no baseboard, no GCS, no HW buses).
- r3 extracts the most table facts and wires the most HW links, but picks values silently from several conflicts.
- No run covered more than about 30% of the HW interfaces, or more than 7 of the 29 conflicts.

---

## 5. Aggregate: sharp edges ranked (silent-wrong first, then by cost)

1. **Cross-run binary execution (silent wrong model, exit 0).**
   - What happens: every `rsysdsl new` crate here is `px4-model` with bin `emit`, and with a shared `CARGO_TARGET_DIR`, `cargo run --bin emit` runs whatever binary is at `debug/emit`. Audit and lint then pass on the wrong model.
   - Runs: r1 #6-#8 (caught only by grep); r2 #7/#15 and r3 C4/C10 exposed, never checked.
   - Fix: **trial setup** (a target dir per run, or unique crate names) and **tool/missing feature**:
     - `rsysdsl new` should name the bin `<crate>-emit`.
     - emit should stamp the crate name and a source hash into the .sysml header.
     - audit/reconcile could warn when the header does not match `--files` expectations.
2. **`reconcile` conflict accounting is circular and string-based, so PASS gives false assurance.**
   - What happens:
     - R004 checks only that the run's *own* KG conflict ids appear somewhere in docs or TBD reasons. The runs listed 8, 10 and 6 conflicts, against 29 in the key.
     - Conflict values chosen silently (r1 480 MHz and FRAM SPI5; r3 BMM150 I2C4, 8 PWM, MAVLink-only companion) never surface.
     - The status is PASS even with 5/21 KG entities matched (r2).
   - Runs: all; r1 and r3 noted the string check.
   - Fix: **missing feature** (a conflict candidate generator in the scan→KG step: same quantity or attribute with different values or buses across passages); **tool** (PASS gated on an entity-coverage threshold; R004 satisfied by a TBD on the *element* that carries the value, not by any substring).
3. **Provenance coverage is element-level, not value-level.**
   - What happens: r2's `cores = 1` (no corpus source) still yields "Provenance 26/26 (100%)". R003 checks for a `Source:` / doc-stem token per part or requirement, not per defaulted attribute.
   - Runs: r2 (leak); r1 and r3 (R003 token-only).
   - Fix: **tool** (count every attribute with a `default` as needing its own provenance or `evidence`/`tbd_value`).
4. **Template defaults leak into models.**
   - What happens: `PATTERNS.md:730` ships `cores = 1, maxUtilization = 0.69` as literal defaults; r2 copied `cores = 1`. AGENTS Golden Rule 3 forbids exactly this, but the template models it.
   - Runs: r2.
   - Fix: **docs** (templates use `tbd_value = "..."` or are marked "example values, do not copy").
5. **`budget` reports PASS with 0 contributors / unresolved roles.**
   - What happens: every run (and my re-runs) shows "Overall Status: PASS"; mass, power, waste heat and cost at 0.00 (0 contributors); r2 has `PAB.latency` unresolved and the result is still PASS. The output reads as a verified budget.
   - Runs: r1, r2 (both noted it as vacuous); r3 reproduced.
   - Fix: **tool bug** (status `not_applicable` / `incomplete` when a domain has no contributors or has unresolved roles).
6. **`audit --strict` passes while nothing is verified.**
   - What happens: 7-12 open TBDs, and all 4-6 requirement evaluations `unknown`. Only `--maturity` gates TBDs; the brief's gate (`audit --strict`) is weaker than it looks.
   - Runs: r3 (sharp edge 9), r1.
   - Fix: **docs** (the protocol and AGENTS gate should include `--maturity`); **tool** (summary line `requirements: 0 pass / N unknown`, `open TBDs: N`).
7. **Bus rates silently blank (G-2 never surfaced).**
   - What happens: to avoid the invented inherited defaults on `UartChannel` / `I2cChannel` / `SpiChannel` / `CanFdChannel` (115200, 400 kHz, 10 MHz...), r1 specialised `DigitalBusChannel`. That is valid, but it leaves rates blank with no TBD, and lint reports "0 definitions inheriting sysml-std defaults", so nothing flags the gap. r3 used custom symmetric ports.
   - Runs: r1, r3.
   - Fix: **docs** (the PATTERNS bus pattern should show the blank redefine `redefines = "bitRate", tbd_value = ...`); **missing feature** (lint info "interface without rate or protocol attributes").
8. **Unit table inconsistencies (1 failed compile in r2 and in r3).**
   - What happens:
     - `MHz` and `degC` are in `crates/sysml-core/src/units.rs` but rejected (r3).
     - `ohm` is rejected while `Ω` is accepted (r2).
     - `mm` is accepted (r3), while r1 believed it was not and converted.
     - There is no byte/bit unit for RAM, flash or USB rate (r1, r3), so 1 MB / 2 MB / 480 Mbit stayed in docs only.
   - Fix: **tool bug** (align units.rs with the OMG check; accept the ASCII alias `ohm`); **docs** (ERRORS.md: the exact accepted spellings); **missing feature** (information units).
9. **Rust `use` vs `#[sysml::import]` mismatch.**
   - What happens: `DataBusPort` compiles through `sysml_std::prelude`, but its SysML package is `SysmlStdFlows`, not `SysmlStdComms`. The result is 27 audit `model_ref` errors with no hint.
   - Runs: r1.
   - Fix: **tool** (auto-import the owning std package, or name the package in the audit error).
10. **No scan→KG producer and no automatic aliasing.**
    - What happens: all three runs hand-wrote the `ENTITIES` table (curated from the corpus). Canonicals must be identifiers to match model names, so corpus spellings survive only as aliases (r2, r3). The hand grouping fragments CU-1 (r2: 3 entities, r3: 2), and none of the 3 builders produced the KG §2 alias sets (CU-1 has 39 forms in the key; the runs used 4-6).
    - Fix: **missing feature** (a `docmem`→`KgExport` tool with `X (Y)` / "also known as" / table-header mining; reconcile matching on normalised names).
11. **Reconcile matching gaps.**
    - What happens: R001 cannot match state defs, protocols or terms, and there is no out-of-scope marker (all runs). R003 needs a literal token (r1, r3). R004 ignores transition-level TBDs (r2 had to move the TBD onto the owning part).
    - Fix: **tool**.
12. **PDF text extracts have no section structure.**
    - What happens: the layout-mode .txt gives passages without headings, so page citations are by hand (r3). Table rows survive, which helped r3's [T] recall (12/22).
    - Fix: **missing feature** (docmem page markers as sections).
13. **Low-cost items.**
    - The scaffold tests assume the placeholder model and must be rewritten (r3). **docs/tool**
    - Lint `overlapping_guards` false positive on `a && !b` vs `b` (r2, info). **tool**
    - `refute` scope is misunderstood (r2's explanation; r3 skipped it). **docs**
14. **Trial setup issues.**
    - AGENTS.md was updated mid-trial and now advertises the forbidden `examples/px4_fmuv6x/` (all three noticed; none opened it).
    - A usage-limit interruption hit every run.
    - Fix: **trial setup**.

## 6. Classification uncertainties
- r3 `FMUv6X` vs `FMUM`: I counted this as a borderline duplicate. The decomposition (product = module + baseboard) is defensible, but the key lists FMUM as an alias of CU-1.
- r1 "CONFLICT-I2C-COUNT" (3 (+NFC) vs I2C1..4): I counted it as a weak/spurious conflict, not credited, because I2C4 is internal and the DS-010 table lists external interfaces. I did not count it as misuse.
- r1 PAB channel TBD ("pinout is in DS-010 but not modelled"): I counted it as borderline misuse (a scope deferral as a TBD on given information), because the reason is honest.
- r2 `cores = 1`: I counted it as leakage. "M7 processor U1" plus STM32H753 implies single-core only with outside knowledge, and the value matches the PATTERNS template.
- r3 `pin_count = 150` (100 + 50): I treated it as traced-by-arithmetic, not leakage.
- Interface counts: PAB X1+X2 modelled as one link was credited to both IF-1 and IF-2. Ports with no connect got half credit.
- r2 and r3 emit-race exposure: the final files are correct, but nothing in their logs shows they checked. I did not count their emits as friction failures.
- [T] counting: an item counts as "used" when it appears anywhere in the model (an attribute, a port, a part, a doc or a TBD reason). Many r1 and r3 [T] facts are doc-only, not attributes.
