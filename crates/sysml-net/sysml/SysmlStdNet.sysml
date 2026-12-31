/*
 * SysmlStdNet - domain library for time-synchronized, switched-Ethernet sensor networks with
 * closed-loop control (IEEE 802.1AS gPTP, IEEE 802.1Q TSN shaping, IPv4/IPv6 UDP).
 *
 * GENERATED: do not edit. The definitions come from the Rust types of crates/sysml-net
 * (src/net/vocabulary.rs), the rest from SysmlStdNetRest.sysml. After a change there:
 *     REGENERATE=1 cargo test -p sysml-net --test library
 *
 * Every knob the simulator reads has a visible default here; models override with `:>> x = v`
 * and the CLI with `--set path=v`.
 */
library package SysmlStdNet {
    doc /* Networked sensing, time sync and feedback control on a shared Ethernet substrate. */
    private import ScalarValues::*;
    private import ISQ::*;
    private import SI::*;
    private import Time::*;
    private import Metaobjects::SemanticMetadata;

    enum def Criticality {
        doc /* Traffic intent; drives default PCP mapping, monitors and the interference report. */
        enum sync;
        enum safety;
        enum control;
        enum sensing;
        enum management;
        enum bestEffort;
    }

    enum def IpVersion {
        enum ipv4;
        enum ipv6;
    }

    enum def TxPattern {
        doc /* How a sensor spreads one frame's datagrams over its active window. */
        enum paced;
        enum perLineBurst;
        enum singleBurst;
    }

    enum def TimestampPoint {
        doc /* Where event messages are timestamped; sets which delays gPTP can compensate. */
        enum phy;
        enum mac;
        enum software;
    }

    enum def BridgeKind {
        doc /*
            timeAware: 802.1AS relay with residence-time correction. transparent: plain switch
            (queueing becomes time error).
        */
        enum timeAware;
        enum transparent;
    }

    enum def ForwardingMode {
        doc /* Saved as "is it cut-through". */
        enum storeAndForward;
        enum cutThrough;
    }

    enum def LoopProtection {
        doc /* A bridge's protection against layer-2 loops (spanning tree or ring protection). */
        enum none;
        enum stp;
        enum rstp;
        enum mstp;
        enum erps;
    }

    enum def ManagementEventKind {
        doc /* What a switch's management controller is told to do. */
        enum settingsUpdate;
        enum firmwareUpdate;
        enum reboot;
    }

    enum def UnknownMulticastAction {
        doc /* What a bridge does with a multicast frame its table has no entry for. */
        enum flood;
        enum drop;
    }

    enum def ShaperKind {
        enum strictPriority;
        enum creditBased;
        enum timeAware;
        enum asynchronous;
    }

    enum def TimeSource {
        doc /*
            What keeps a grandmaster's time: its own oscillator, or an external reference such as
            GPS (true time).
        */
        enum oscillator;
        enum external;
    }

    enum def ExecutionModel {
        doc /* When a controller reads inputs and writes outputs. */
        enum eventTriggered;
        enum timeTriggered;
        enum logicalExecutionTime;
    }

    enum def TraceLevel {
        enum off;
        enum summary;
        enum events;
        enum full;
    }

    enum def DistributionKind {
        enum fixed;
        enum uniform;
        enum normal;
        enum exponential;
    }

    enum def TcamStage {
        doc /* Where in the switch a TCAM rule looks at a frame. */
        enum ingress;
        enum egress;
    }

    enum def PortVectorMode {
        doc /* How the TCAM port vector modifies the destination set from the VLAN bridge. */
        enum replace;
        enum add;
        enum intersect;
    }

    enum def VlanTagMode {
        doc /* Wire tagging for a physical member of a VLAN. */
        enum tagged;
        enum untagged;
    }

    enum def MeterTraffic {
        enum broadcast;
        enum knownMulticast;
    }

    attribute def DurationDistribution {
        doc /* A random duration; `fixed` uses only `mean`. Seeds come from SimulationConfig. */
        attribute kind : DistributionKind default DistributionKind::fixed;
        attribute mean : DurationValue default 0.0 [s];
        attribute spread : DurationValue default 0.0 [s] {
            doc /* Std-dev (normal) or half-width (uniform). */
        }
        attribute bound : DurationValue default 0.0 [s] {
            doc /* Hard upper bound used by worst-case analysis. */
        }
    }

    part def ClockServo {
        doc /* The settings of a PI clock servo of a gPTP slave. `ServoLoop` is the servo at work. */
        attribute kp : Real default 0.7 {
            doc /* Fraction of the measured phase error removed per Sync. */
        }
        attribute ki : Real default 0.4 {
            doc /* Frequency gain on the offset/interval slope. */
        }
        attribute freqClampPpm : Real default 500.0;
        attribute maxFreqStepPpm : Real default 50.0;
        attribute stepThreshold : DurationValue default 0.001 [s] {
            doc /* Offsets above this are stepped, not slewed. */
        }
        attribute lockThreshold : DurationValue default 1E-6 [s] {
            doc /* |offset| below this counts as locked. */
        }
        attribute lockCount : Natural default 3 {
            doc /* Consecutive in-threshold Syncs: locking -> locked. */
        }
    }

    item def SyncMeasured {
        doc /* One Sync has been measured: the Follow_Up is there, and with it the grandmaster's time. */
        attribute offset : DurationValue {
            doc /* The clock's time minus the grandmaster's, at the ingress of the Sync. */
        }
        attribute interval : DurationValue {
            doc /* Time since the Sync before it; 0 for the first one. */
        }
        attribute rateRatio : Real {
            doc /* The grandmaster's rate over that of the clock's own oscillator. */
        }
    }

    item def SyncLost {
        doc /* No Sync came for longer than the profile's `syncReceiptTimeout`. */
    }

    part def ServoLoop {
        doc /* A clock servo at work: its settings, and what it has worked out from the Syncs so far. */
        attribute integralPpm : Real default 0.0 {
            doc /* The frequency correction of the clock: the integral part of the controller. */
        }
        attribute offsetRemoved : Real default 0.0 {
            doc /*
                The fraction of the measured offset that the last Sync took out of the clock: the
                proportional part.
            */
        }
        attribute consecutiveInLock : Integer default 0 {
            doc /* Syncs in a row with an offset within `lockThreshold`. */
        }
        part settings : ClockServo;
        exhibit state servoState : ServoState;
    }

    calc def limited {
        doc /* `value`, but at most `bound` away from zero. */
        in value : Real;
        in bound : Real;
        return result : Real = RealFunctions::min(RealFunctions::max(value, -bound), bound);
    }

    action def SetClock {
        inout servo : ServoLoop;
        in rateRatio : Real;
        doc /*
            Too far off to steer: set the clock to the grandmaster's time, and take the frequency from
            the rate ratio.
        */
        assign servo.offsetRemoved := 1.0;
        then assign servo.integralPpm := limited((rateRatio - 1.0) * 1e6, servo.settings.freqClampPpm);
        then assign servo.consecutiveInLock := 0;
    }

    action def SteerClock {
        inout servo : ServoLoop;
        in offset : DurationValue;
        in interval : DurationValue;
        doc /*
            The PI law. The offset is what the wrong frequency has made of the time since the last
            Sync, so its slope is the error of the frequency.
        */
        if interval > 0.0 {
            attribute slopePpm = offset / interval * 1e6;
            attribute change = limited(-servo.settings.ki * slopePpm, servo.settings.maxFreqStepPpm);
            then assign servo.integralPpm := limited(servo.integralPpm + change, servo.settings.freqClampPpm);
        }
        then assign servo.offsetRemoved := servo.settings.kp;
        then if RealFunctions::abs(offset) <= servo.settings.lockThreshold {
            assign servo.consecutiveInLock := servo.consecutiveInLock + 1;
        } else {
            assign servo.consecutiveInLock := 0;
        }
    }

    action def FollowSync {
        inout servo : ServoLoop;
        in offset : DurationValue;
        in interval : DurationValue;
        in rateRatio : Real;
        doc /* What the servo does at a Sync once its clock has been set. */
        if RealFunctions::abs(offset) > servo.settings.stepThreshold {
            action setClock : SetClock {
                inout servo = FollowSync::servo;
                in rateRatio = FollowSync::rateRatio;
            }
        } else {
            action steerClock : SteerClock {
                inout servo = FollowSync::servo;
                in offset = FollowSync::offset;
                in interval = FollowSync::interval;
            }
        }
    }

    action def ForgetLock {
        inout servo : ServoLoop;
        doc /* The Syncs before this no longer count for the lock. */
        assign servo.consecutiveInLock := 0;
    }

    state def ServoState {
        doc /* How well a clock follows its grandmaster. A grandmaster's own clock is `locked`. */
        ref part target : ServoLoop;
        entry;
        then unlocked;
        state unlocked {
            doc /* No Sync yet, or the gPTP stack has restarted. */
        }
        state locking;
        state locked;
        state holdover {
            doc /* The Syncs stay away: the clock runs on at the last frequency. */
        }
        transition first unlocked accept payload : SyncMeasured do action setClock : SetClock {
            inout servo = target;
            in rateRatio = payload.rateRatio;
        } then locking;
        transition first locking accept payload : SyncMeasured if RealFunctions::abs(payload.offset) <= target.settings.lockThreshold and target.consecutiveInLock + 1 >= target.settings.lockCount do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locked;
        transition first locking accept payload : SyncMeasured if RealFunctions::abs(payload.offset) > target.settings.lockThreshold or target.consecutiveInLock + 1 < target.settings.lockCount do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locking;
        transition first locking accept payload : SyncLost do action forgetLock : ForgetLock {
            inout servo = target;
        } then holdover;
        transition first locking accept payload : Restart do action forgetLock : ForgetLock {
            inout servo = target;
        } then unlocked;
        transition first locked accept payload : SyncMeasured if RealFunctions::abs(payload.offset) <= target.settings.lockThreshold do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locked;
        transition first locked accept payload : SyncMeasured if RealFunctions::abs(payload.offset) > target.settings.lockThreshold do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locking;
        transition first locked accept payload : SyncLost do action forgetLock : ForgetLock {
            inout servo = target;
        } then holdover;
        transition first locked accept payload : Restart do action forgetLock : ForgetLock {
            inout servo = target;
        } then unlocked;
        transition first holdover accept payload : SyncMeasured if RealFunctions::abs(payload.offset) <= target.settings.lockThreshold and target.consecutiveInLock + 1 >= target.settings.lockCount do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locked;
        transition first holdover accept payload : SyncMeasured if RealFunctions::abs(payload.offset) <= target.settings.lockThreshold and target.consecutiveInLock + 1 < target.settings.lockCount do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then holdover;
        transition first holdover accept payload : SyncMeasured if RealFunctions::abs(payload.offset) > target.settings.lockThreshold do action followSync : FollowSync {
            inout servo = target;
            in offset = payload.offset;
            in interval = payload.interval;
            in rateRatio = payload.rateRatio;
        } then locking;
        transition first holdover accept payload : Restart do action forgetLock : ForgetLock {
            inout servo = target;
        } then unlocked;
    }

    part def PtpClock :> Clock {
        doc /* Local oscillator plus gPTP servo. Each node redefines `localClock` to its PtpClock. */
        attribute nominalDriftPpm : Real default 25.0 {
            doc /* |drift| bound; each clock draws its drift in +-bound from (seed, path). */
        }
        attribute driftWanderPpmPerS : Real default 0.0 {
            doc /* Random-walk intensity of the drift. */
        }
        attribute initialOffset : DurationValue default 0.001 [s] {
            doc /* |offset| bound at t = 0 (`initialOffset`). */
        }
        attribute driftPpm : Real[0..1] {
            doc /* Exact drift; replaces the draw. */
        }
        attribute startOffset : DurationValue[0..1] {
            doc /* Exact offset at t = 0; replaces the draw. */
        }
        attribute timestampResolution : DurationValue default 8E-9 [s];
        attribute timestampPoint : TimestampPoint default TimestampPoint::phy;
        attribute timestampJitter : DurationDistribution;
        attribute domains : String[0..*] {
            doc /* The gPTP domains this clock follows, by name. Empty: every domain that reaches its port. */
        }
        attribute ethPort : String[0..1];
        part servo : ClockServo;
    }

    attribute def GptpProfile {
        doc /*
            How one gPTP domain runs: P2P (peer delay) mechanism, fixed grandmaster. Intervals are
            log2 seconds as in 802.1AS.
        */
        attribute domainNumber : Natural default 0 {
            doc /* 0 to 127, different for every domain of a network. */
        }
        attribute logSyncInterval : Integer default -3;
        attribute logPdelayReqInterval : Integer default 0;
        attribute logAnnounceInterval : Integer default 0 {
            doc /* Kept for the model; no Announce is simulated. */
        }
        attribute syncReceiptTimeout : Natural default 3 {
            doc /* Sync intervals without a Sync before a slave enters holdover. */
        }
        attribute allowedLostResponses : Natural default 3;
        attribute neighborPropDelayThresh : DurationValue default 8E-7 [s];
        attribute bmcaEnabled : Boolean default false {
            doc /* Not simulated: a warning says so and the grandmaster stays fixed. */
        }
        attribute twoStep : Boolean default true;
        attribute asCapableStatic : Boolean default true {
            doc /*
                Ports are asCapable from start-up (automotive profile). When false, a port is asCapable
                only while Pdelay works: at most `allowed_lost_responses` lost in a row and a mean link
                delay within `neighbor_prop_delay_thresh_s` (802.1AS 11.2.13).
            */
        }
        attribute neighborRateRatioWindow : Natural default 8 {
            doc /* Pdelay exchanges the neighborRateRatio estimate spans. */
        }
        attribute ptpPcp : Natural default 7 {
            doc /*
                Egress priority of gPTP frames inside a node; on the wire they are untagged (802.1AS)
                unless the port has a `gptp_vlan`.
            */
        }
    }

    attribute def GptpSyncLink {
        doc /*
            Select the master end of a physical link in a static gPTP domain.
            The opposite end is the slave. Both ends initiate Pdelay independently.
        */
        attribute link : String default "";
        attribute master : String default "";
        attribute masterLogPdelay : Integer[0..1];
        attribute slaveLogPdelay : Integer[0..1];
    }

    attribute def TimeStep {
        doc /* A jump of a grandmaster's time. */
        attribute atTime : DurationValue default 0.0 [s];
        attribute change : DurationValue default 0.0 [s] {
            doc /* Positive: forwards. */
        }
    }

    part def GptpDomain {
        doc /*
            One time domain. A system may hold several, each with its own profile and domainNumber;
            the lowest domainNumber is the main one. `grandmaster` names the GM clock.
        */
        attribute profile : GptpProfile;
        attribute syncLinks : GptpSyncLink[0..*] {
            doc /*
                The links that carry Sync, each with its master end: the whole tree, fixed. Empty: the
                shortest paths from the grandmaster.
            */
        }
        attribute timeSource : TimeSource default TimeSource::oscillator {
            doc /* What keeps the grandmaster's time. */
        }
        attribute timeSteps : TimeStep[0..*] {
            doc /*
                Jumps of the grandmaster's time during the run (a GPS correction, a manual set). The
                domain is monotonic without them.
            */
        }
        attribute ptpEpoch : Real default 1767225637 {
            doc /*
                PTP (TAI) seconds the grandmaster's clock reads at simulation time 0; every gPTP
                timestamp on the wire is this plus the node's local time.
            */
        }
        attribute currentUtcOffset : Integer default 37 {
            doc /* TAI - UTC (s): hosts stamp application data with UTC (PTP time minus this). */
        }
        attribute timeStep : DurationValue[0..1];
        attribute timeStepAt : DurationValue default 0.0 [s];
        ref grandmaster[0..1] : PtpClock {
            doc /*
                The node whose clock is the grandmaster, or one of its further clocks
                (`ecu1.clockB`); absent: the first grandmaster-capable node.
            */
        }
    }

    attribute def FrameSizeLimits {
        doc /* Ethernet wire lengths in bytes, including the FCS and excluding preamble and IFG. */
        attribute rxUntagged : StorageCapacityValue default 0 [B];
        attribute rxTagged : StorageCapacityValue default 0 [B];
        attribute tx : StorageCapacityValue default 0 [B];
    }

    port def EthPort {
        doc /* A full-duplex Ethernet MAC/PHY port. */
        attribute linkSpeed : BinaryDigitRateValue default 1000000000.0 [bit/s] {
            doc /* A link runs at the slower of its two ends. */
        }
        attribute phyTxLatency : DurationValue default 0.0 [s];
        attribute phyRxLatency : DurationValue default 0.0 [s];
        attribute gptpVlan : Natural[0..1] {
            doc /* Optional 802.1Q tag used by gPTP messages on this modeled port. */
        }
        attribute frameSizeLimits : FrameSizeLimits[0..1];
        attribute macAddress : String[0..1] {
            doc /* Absent: derived from the model's structure, unique by construction. */
        }
        attribute ipAddress : String[0..1] {
            doc /* "192.168.1.10" or "fd00::10". */
        }
        attribute prefixLength : Natural[0..1];
        attribute vlans : Natural[0..*] {
            doc /* VLANs the port carries; empty: `native_vlan` only. */
        }
        attribute nativeVlan : Natural default 1;
        attribute pcpToQueue : Natural[0..8] {
            doc /* The port's own PCP -> queue map, used when the node's egress gives none; absent: identity. */
        }
        attribute allow : String[0..*] {
            doc /* Configuration checks this port may fail on purpose. */
        }
    }

    interface def EthLink {
        doc /* Full-duplex cable. `delayAsymmetry` is the uncompensable part for gPTP. */
        attribute propagationDelay : DurationValue default 2.5E-8 [s];
        attribute delayAsymmetry : DurationValue default 0.0 [s] {
            doc /* A->b is propagationDelay + delayAsymmetry/2. */
        }
        attribute bitErrorRate : Real default 0.0;
        attribute connectedAt : DurationValue default 0.0 [s] {
            doc /*
                When the cable is plugged in; 0: before the run starts. The times of the cable are
                simulation times.
            */
        }
        attribute disconnectedAt : DurationValue[0..1] {
            doc /* When the cable breaks or is pulled out; absent: never. */
        }
        attribute reconnectedAt : DurationValue[0..1] {
            doc /* When it is in again after `disconnectedAt`; absent: never. */
        }
        attribute linkUpTime : DurationValue default 0.0 [s] {
            doc /*
                How long the two ends take to find each other's signal, once both have power and the
                cable is in ([`LinkState`]). Until then a frame sent into the link is lost.
            */
        }
        attribute allow : String[0..*] {
            doc /* Checks this link may fail on purpose ("l2_loop: <reason>"). */
        }
        end a : EthPort;
        end b : EthPort;
    }

    part def EgressPort {
        doc /* One egress port with up to 8 traffic-class queues. */
        attribute shaper : ShaperKind default ShaperKind::strictPriority;
        attribute pcpToQueue : Natural[0..8] {
            doc /* Absent: identity (PCP p -> queue p; queue 7 served first). */
        }
        attribute preemptionEnabled : Boolean default false {
            doc /* 802.1Qbu / 802.3br. */
        }
        attribute cellSize : StorageCapacityValue[0..1] {
            doc /* Optional buffer cell/block granularity in bytes (e.g. 256 B). Absent: byte-exact. */
        }
        attribute maxFrames : Natural[0..1] {
            doc /* Optional per-queue frame/descriptor cap. Absent: unlimited descriptors. */
        }
        attribute expressQueueMask : Natural default 128;
        attribute gcl : GateControlList[0..1];
        part queues[1..8] : EgressQueue;
    }

    item def PowerOn {
        doc /* The supply voltage is there. */
    }

    item def PowerOff {
        doc /* The supply voltage is gone. */
    }

    part def PowerSupply {
        doc /* A node's power supply: when it is switched on, and how long the node then takes to run. */
        attribute onAt : DurationValue default 0.0 [s] {
            doc /* 0: before the run starts. */
        }
        attribute bootTime : DurationValue default 0.0 [s] {
            doc /*
                From power-on until the node's software runs. A switch with a management controller
                counts the controller's own `bootTime` after this.
            */
        }
        attribute offAt : DurationValue[0..1] {
            doc /* When the power fails or is switched off; absent: never. */
        }
        attribute onAgainAt : DurationValue[0..1] {
            doc /* When it is back after `offAt`; absent: never. */
        }
        exhibit state powerState : PowerState;
    }

    state def PowerState {
        doc /* Whether a node works. */
        ref part target : PowerSupply;
        entry;
        then off;
        state off;
        state starting {
            doc /* It has power, and its software is not up yet. */
        }
        state running;
        transition first off accept PowerOn then starting;
        transition first starting accept PowerOff then off;
        transition first starting accept after target.bootTime then running;
        transition first running accept PowerOff then off;
    }

    item def SignalFound {
        doc /* The cable is in, and both ends have power. */
    }

    item def SignalLost {
        doc /* The cable is out, or an end has no power. */
    }

    part def LinkStartup {
        doc /* A link that comes up or goes down during the run. */
        attribute linkUpTime : DurationValue default 0.0 [s] {
            doc /* The link's `linkUpTime`. */
        }
        exhibit state linkState : LinkState;
    }

    state def LinkState {
        doc /* Whether frames get through a link. */
        ref part target : LinkStartup;
        entry;
        then down;
        state down;
        state training {
            doc /* The two ends agree on their signals. */
        }
        state up;
        transition first down accept SignalFound then training;
        transition first training accept SignalLost then down;
        transition first training accept after target.linkUpTime then up;
        transition first up accept SignalLost then down;
    }

    item def UpdateStarted {
        doc /* The controller begins to write a new image to its flash. */
    }

    item def WorkDone {
        doc /* All that an event asked for is done. */
    }

    item def Restart {
        doc /* The controller's CPU starts from reset. */
    }

    item def WriteRules {
        doc /* Write the TCAM rules that the event turns on (or off), one table entry each. */
        attribute enable : Boolean;
    }

    item def WriteTable {
        doc /* Write one other entry of a switch table. */
    }

    item def WriteFlashSector {
        doc /* Erase and program one flash sector. */
    }

    item def SettingsSaved {
        doc /* The settings in flash are now those in use. */
    }

    item def RestoreRules {
        doc /*
            Write the TCAM rules as the saved settings have them, and the multicast entries that a
            reset of the switch core has cleared.
        */
    }

    item def StartForwarding {
        doc /* The switch core forwards frames again. */
    }

    action def WriteFlash {
        in size : Real;
        in sector : Real;
        inout work : Occurrences::Occurrence;
        doc /* Fill flash sectors, one after the other, until `size` bytes are written. */
        attribute left = size;
        then while left > 0.0 {
            send new WriteFlashSector() to work;
            then assign left := left - sector;
        }
    }

    action def UpdateSettings {
        in 'event' : ManagementEvent;
        in controller : SwitchManagement;
        inout work : Occurrences::Occurrence;
        doc /* The work of a settings update: switch tables first, then flash. */
        send new WriteRules(enable = false) to work;
        then send new WriteRules(enable = true) to work;
        then for step in 1 .. 'event'.tableWrites {
            send new WriteTable() to work;
        }
        then if 'event'.save {
            action writeFlash : WriteFlash {
                in size = controller.settingsSize;
                in sector = controller.flashSector;
                inout work = UpdateSettings::work;
            }
            then send new SettingsSaved() to work;
        }
    }

    action def HandleEvent {
        in 'event' : ManagementEvent;
        in controller : SwitchManagement;
        inout work : Occurrences::Occurrence;
        doc /* The work an event asks of the controller, in order. Other tasks get in between. */
        if 'event'.kind == ManagementEventKind::settingsUpdate {
            action updateSettings : UpdateSettings {
                in 'event' = HandleEvent::'event';
                in controller = HandleEvent::controller;
                inout work = HandleEvent::work;
            }
        } else {
            if 'event'.kind == ManagementEventKind::firmwareUpdate {
                action writeFlash : WriteFlash {
                    in size = 'event'.imageSize;
                    in sector = controller.flashSector;
                    inout work = HandleEvent::work;
                }
            }
            then send new Restart() to work;
        }
    }

    action def RestoreSettings {
        inout work : Occurrences::Occurrence;
        doc /* The first work after a boot. */
        send new RestoreRules() to work;
        then send new StartForwarding() to work;
    }

    state def ControllerState {
        doc /* What a switch's controller is doing. gPTP waits while it boots. */
        ref part target : SwitchManagement;
        entry;
        then running;
        state running;
        state updating;
        state booting;
        transition first running accept UpdateStarted then updating;
        transition first running accept Restart then booting;
        transition first updating accept WorkDone then running;
        transition first updating accept Restart then booting;
        transition first booting accept after target.bootTime then running;
    }

    part def ManagementEvent {
        doc /* Something a switch's controller does during the run (one after the other, in time order). */
        attribute kind : ManagementEventKind default ManagementEventKind::settingsUpdate;
        attribute atTime : DurationValue default 0.0 [s] {
            doc /* Simulation time. */
        }
        attribute tableWrites : Natural default 0 {
            doc /* `SettingsUpdate`: further table entries to write (VLANs, addresses). They cost time only. */
        }
        attribute save : Boolean default true {
            doc /*
                `SettingsUpdate`: also write the settings to flash. Without it a reboot brings the old
                rules back.
            */
        }
        attribute imageSize : StorageCapacityValue default 262144.0 [B] {
            doc /* `FirmwareUpdate`: size of the image. */
        }
        ref disableRules[0..*] : TcamRule {
            doc /*
                `SettingsUpdate`: the bridge's TCAM rules (by name) to turn off, then those to turn on.
                Each takes effect when the CPU has written it.
            */
        }
        ref enableRules[0..*] : TcamRule;
    }

    part def MulticastControl {
        doc /*
            How a switch's controller directs multicast (IGMP or MLD snooping). Listeners tell the
            switch which groups they want; its CPU keeps that list in its RAM and writes the switch's
            multicast table, by which the hardware copies the frames. Before that a group is unknown:
            `unknownMulticast` says what happens to it. A reboot forgets the list; the switch then asks
            the listeners again. The default times and sizes are plausible, not from a data sheet.
        */
        attribute messageWork : DurationDistribution {
            doc /* CPU time to take in, or to build and send, one message about a group. */
            attribute :>> mean default 3E-5 [s];
        }
        attribute memory : StorageCapacityValue default 65536.0 [B] {
            doc /* RAM for the list of listeners and for the packets that wait to be forwarded in software. */
        }
        attribute membershipSize : StorageCapacityValue default 64.0 [B] {
            doc /* RAM that one listener of one group takes. A listener that finds no room is refused. */
        }
        attribute queryInterval : DurationValue default 125.0 [s] {
            doc /* The switch asks again who listens. Who misses two rounds is taken off the list. */
        }
        attribute maxResponseTime : DurationValue default 10.0 [s] {
            doc /* Listeners answer within this time, each at a random point of it. */
        }
        attribute softwareForwarding : Boolean default false {
            doc /*
                Packets of a group that the switch's table does not have go to the CPU, which forwards
                them to the listeners on its list.
            */
        }
        attribute forwardWork : DurationDistribution {
            doc /* CPU time to forward one packet in software. */
            attribute :>> mean default 5E-5 [s];
        }
    }

    part def SwitchManagement {
        doc /*
            A switch's management controller: one CPU on an internal port of the switch core. It
            runs the gPTP of every port and every domain, writes the switch tables, keeps the
            settings in flash and updates itself. Timestamps are still taken at the ports; the
            messages wait for this CPU, so the ports and clocks can disturb each other. The default
            times are plausible, not from a data sheet: set your controller's. Its events are parts:
            `part update : ManagementEvent { ... }`.
        */
        attribute internalPort : String default "port0" {
            doc /* The internal port of the switch core it is on. Not one of the bridge's `ports`. */
        }
        attribute linkSpeed : BinaryDigitRateValue default 100000000.0 [bit/s];
        attribute linkLatency : DurationValue default 5E-6 [s] {
            doc /* Switch core and PHY latency between a front port and the CPU, each way. */
        }
        attribute portTag : StorageCapacityValue default 4 [B] {
            doc /* Bytes added to a frame on the internal port to name its front port. */
        }
        attribute queueLimit : Natural default 32 {
            doc /* Tasks that may wait for the CPU. One more is dropped, with its gPTP message. */
        }
        attribute ptpFirst : Boolean default false {
            doc /* Take waiting gPTP work before the rest. A task that runs is never interrupted. */
        }
        attribute ptpReceive : DurationDistribution {
            doc /* CPU time to take in one gPTP message. */
            attribute :>> mean default 2E-5 [s];
        }
        attribute ptpTransmit : DurationDistribution {
            doc /* CPU time to build and send one gPTP message. */
            attribute :>> mean default 2E-5 [s];
        }
        attribute timestampRead : DurationDistribution {
            doc /* Time to read one hardware timestamp from the switch core (its register bus). */
            attribute :>> mean default 5E-5 [s];
        }
        attribute servoUpdate : DurationDistribution {
            doc /* CPU time of one clock servo update (one per Follow_Up from the grandmaster's side). */
            attribute :>> mean default 2E-5 [s];
        }
        attribute tableWrite : DurationDistribution {
            doc /* Time to write one entry of a switch table (TCAM, VLAN, address). */
            attribute :>> mean default 0.0001 [s];
        }
        attribute backgroundPeriod : DurationValue[0..1] {
            doc /* Other periodic work of the same CPU; absent: none. */
        }
        attribute backgroundWork : DurationDistribution;
        attribute flashSector : StorageCapacityValue default 4096.0 [B];
        attribute flashSectorWrite : DurationDistribution {
            doc /* Time to erase and program one flash sector. */
            attribute :>> mean default 0.045 [s];
        }
        attribute flashBlocksCpu : Boolean default true {
            doc /* The CPU stands still while a sector is written (code runs from the same flash). */
        }
        attribute settingsSize : StorageCapacityValue default 4096.0 [B] {
            doc /* Size of the saved settings. */
        }
        attribute bootTime : DurationValue default 0.2 [s] {
            doc /* From reset until the CPU runs again (boot loader, start-up, reading the settings). */
        }
        attribute bootResetsSwitch : Boolean default false {
            doc /*
                A reboot also resets the switch core: no frame is forwarded and the tables are empty until
                the CPU has written them again. Otherwise the core goes on with what it has.
            */
        }
        attribute coldStart : Boolean default false {
            doc /* The run starts with the CPU booting; otherwise it is already running at t = 0. */
        }
        ref inactiveRules[0..*] : TcamRule {
            doc /*
                The bridge's TCAM rules (by name) that the saved settings do not have: off until an event
                enables them.
            */
        }
        part multicast[0..1] : MulticastControl {
            doc /* The CPU directs multicast; absent: the multicast table is there from the start. */
        }
        part events[0..*] : ManagementEvent;
        exhibit state operation : ControllerState;
    }

    enum def VlanEditKind {
        enum preserve;
        enum keepWire;
        enum drop;
        enum pushService;
        enum tag;
        enum replace;
        enum insert;
        enum remove;
    }

    attribute def VlanEdit {
        doc /* Edits to a single 802.1Q header. */
        attribute kind : VlanEditKind default VlanEditKind::preserve;
        attribute vid : Natural[0..1];
        attribute pcp : Natural[0..1];
    }

    attribute def TcamEgress {
        doc /* Wire and queue settings of one TCAM output copy. */
        attribute toPort : String default "";
        attribute queue : Natural[0..1];
        attribute tag : VlanEdit;
    }

    enum def TcamActionKind {
        enum drop;
        enum setPcp;
        enum setQueue;
        enum forward;
        enum forwardVector;
        enum count;
    }

    attribute def TcamAction {
        doc /* What a matching TCAM rule does. */
        attribute kind : TcamActionKind default TcamActionKind::count;
        attribute pcp : Natural[0..1];
        attribute queue : Natural[0..1];
        attribute toPort : String[0..1];
        attribute vlan : Natural[0..1];
        attribute mode : PortVectorMode[0..1];
        attribute allowIngress : Boolean[0..1] {
            doc /* Permit a matched explicit vector to transmit through its ingress. */
        }
        attribute outputs : TcamEgress[0..*];
        attribute mirror : TcamEgress[0..1] {
            doc /* An observational copy. It cannot satisfy a stream listener. */
        }
    }

    enum def PacketEditKind {
        enum vlan;
        enum pcp;
        enum untag;
        enum dstMac;
        enum srcMac;
        enum dscp;
        enum dstIp;
        enum srcIp;
        enum dstPort;
        enum srcPort;
        enum bytes;
    }

    attribute def PacketEdit {
        doc /*
            A change to one field of a frame. A frame without the field stays as it is. The IPv4, UDP and
            TCP checksums are made right again.
        */
        attribute kind : PacketEditKind default PacketEditKind::untag;
        attribute vid : Natural[0..1];
        attribute pcp : Natural[0..1];
        attribute mac : String[0..1];
        attribute dscp : Natural[0..1];
        attribute ip : String[0..1];
        attribute l4Port : Natural[0..1];
        attribute offset : Natural[0..1];
        attribute value : String[0..1];
        attribute mask : String[0..1];
    }

    part def TcamRule {
        doc /*
            A ternary match on a frame's bytes: `(frame[offset + i] & mask[i]) == (value[i] & mask[i])`.
            The rules of a stage are checked in order; the first match acts.
        */
        attribute stage : TcamStage default TcamStage::ingress;
        attribute egressPorts : String[0..*] {
            doc /* Of an egress rule: the ports it is for. Empty matches any. */
        }
        attribute ingressPorts : String[0..*] {
            doc /*
                Empty matches any ingress port. An egress rule with ports leaves the switch's own
                messages alone.
            */
        }
        attribute matchEnvelope : Boolean default false {
            doc /* Match the normalized control key of a framed monitor copy. */
        }
        attribute normalizeUntagged : Boolean default false {
            doc /* Reserve four zero bytes at the tag position of an untagged frame. */
        }
        attribute counter : Natural[0..1] {
            doc /* Optional switch counter shared with other rules on the same bridge. */
        }
        attribute ingressVlan : Natural[0..1] {
            doc /* Select an internal VID and rewrite the outer tag before VLAN admission. */
        }
        attribute offset : Natural default 0;
        attribute value : String default "";
        attribute mask : String default "";
        attribute act : TcamAction;
        attribute edits : PacketEdit[0..*] {
            doc /*
                Changes to the frame, in order, before the action. At ingress they come before the VLAN
                and address tables, which see the changed frame.
            */
        }
    }

    attribute def StaticMacEntry {
        doc /* A permanent unicast destination in the forwarding database. */
        attribute fid : Natural default 0;
        attribute mac : String default "00:00:00:00:00:00";
        attribute toPort : String default "";
    }

    attribute def StaticGroupEntry {
        doc /* A configured multicast group within a forwarding database. */
        attribute fid : Natural default 0;
        attribute mac : String default "00:00:00:00:00:00";
        attribute ports : String[0..*];
    }

    attribute def MacLearning {
        doc /* Bounded dynamic unicast learning. Static entries have separate storage. */
        attribute capacity : Natural default 0;
        attribute ageNs : Natural default 0;
        attribute preventMoves : Boolean default false;
    }

    part def Bridge {
        doc /*
            Switch. timeAware bridges correct gPTP for residence time; transparent ones do not. A
            switch whose gPTP is run by a controller on an internal port adds `part management :
            SwitchManagement { ... }`; without one gPTP costs no time.
        */
        attribute kind : BridgeKind default BridgeKind::timeAware;
        attribute forwarding : ForwardingMode default ForwardingMode::storeAndForward;
        attribute fabricLatency : DurationDistribution {
            attribute :>> mean default 2E-6 [s];
        }
        attribute sharedBuffer : StorageCapacityValue[0..1];
        attribute multicastEntries : Natural[0..1] {
            doc /* Multicast forwarding table size (entries); absent: unlimited. */
        }
        attribute unknownMulticast : UnknownMulticastAction default UnknownMulticastAction::flood {
            doc /* What to do with a multicast frame no table entry matches. */
        }
        attribute loopProtection : LoopProtection default LoopProtection::none;
        attribute allow : String[0..*] {
            doc /* Configuration checks this bridge may fail on purpose. */
        }
        attribute isGrandmasterCapable : Boolean default false;
        attribute parserDepth : StorageCapacityValue default 128 [B] {
            doc /*
                How deep the classifier looks into a frame (bytes): packets keep at least this many bytes
                eagerly, and a TCAM rule beyond it never matches.
            */
        }
        attribute tcamOnly : Boolean default false {
            doc /* Require a TCAM egress decision for data crossing this bridge. */
        }
        part clock : PtpClock;
        part power : PowerSupply;
        part egress : EgressPort;
        part tcam[0..*] : TcamRule {
            doc /*
                Classifier rules on the frame's bytes, for frames that come in and for frames that go
                out; of each kind the first match acts.
            */
        }
        part l2[0..1] : L2Forwarding {
            doc /* VLAN admission and MAC forwarding on TCAM rules without an egress. */
        }
        part management[0..1] : SwitchManagement {
            doc /* The controller on an internal port that runs the switch's gPTP and writes its tables. */
        }
        ref :>> localClock = clock;
        port ports[0..*] : EthPort;
    }

    part def Nic {
        doc /* A saved network has the shaper at the node instead. */
        attribute txQueues : Natural default 8;
        attribute interruptCoalescing : DurationValue default 0.0 [s];
        attribute hwTimestamping : Boolean default true;
        attribute shapingRate : BinaryDigitRateValue[0..1] {
            doc /* Egress token-bucket rate for data; absent: line rate. */
        }
        attribute shapingBurst : StorageCapacityValue default 1542.0 [B];
    }

    part def HostStack {
        doc /* Software path between application and NIC (IP stack, driver, scheduler). */
        attribute txProcessing : DurationDistribution;
        attribute rxProcessing : DurationDistribution;
        attribute reassemblyTimeout : DurationValue default 30.0 [s] {
            doc /* IP fragment reassembly (Linux ipfrag_time). */
        }
        attribute reassemblyBuffer : StorageCapacityValue default 4194304.0 [B] {
            doc /* Linux ipfrag_high_thresh. */
        }
        attribute rxSinkRate : BinaryDigitRateValue[0..1];
        attribute rxSinkBuffer : StorageCapacityValue[0..1];
    }

    part def Workload {
        doc /*
            What one run of a pipeline asks of the station's processor, next to the CPU time of its
            `processingDelay`. It has the pipeline's name.
        */
        attribute memory : StorageCapacityValue default 0.0 [B] {
            doc /* RAM one run needs from its start until its result is ready, beside its input. */
        }
        attribute priority : Natural default 0 {
            doc /* A run of higher priority goes before, and interrupts, one of lower priority. */
        }
        attribute inputRate : BinaryDigitRateValue[0..1] {
            doc /*
                The run's input is worked on at this rate, so larger frames take more CPU time;
                absent: the size makes no difference.
            */
        }
    }

    part def Processor {
        doc /*
            The CPU and the RAM of a station (its `cores`; one if it says nothing). Received frames,
            the runs of its pipelines and the frames it sends share them: each waits for a core, and
            what finds no room in the RAM is lost. Receiving and sending go before the pipelines.
            Without this part they cost nothing and never wait. The default times are assumptions.
        */
        attribute memory : StorageCapacityValue default 67108864.0 [B] {
            doc /* RAM for received frames, the pipelines' work and the frames to send. */
        }
        attribute receiveWork : DurationDistribution {
            doc /* CPU time to take in one Ethernet frame (interrupt, driver, IP stack). */
            attribute :>> mean default 5E-6 [s];
        }
        attribute sendWork : DurationDistribution {
            doc /* CPU time to build one Ethernet frame and hand it to the NIC. */
            attribute :>> mean default 5E-6 [s];
        }
        attribute copyRate : BinaryDigitRateValue[0..1] {
            doc /* The CPU copies every byte it receives or sends at this rate; absent: DMA does it. */
        }
        part workloads[0..*] : Workload {
            doc /* What the pipelines on this station need. One without an entry needs only CPU time. */
        }
    }

    part def EndStation {
        doc /*
            Any network node with its own clock (sensor, ECU, actuator). Further ports (`port eth1 :
            EthPort`) may have their own clocks: `part clock1 : PtpClock { :>> ethPort = "eth1"; }`.
            Ports without one use `clock`. A station does not forward between its ports.
        */
        attribute isGrandmasterCapable : Boolean default false;
        attribute gptpRelay : Boolean default false {
            doc /* Relay gPTP `Sync`/`Follow_Up` as a boundary clock without L2 data switching. */
        }
        attribute timeDomain : String[0..1] {
            doc /*
                The gPTP domain whose time the station's applications use, by name; absent: the first
                domain that reaches it.
            */
        }
        part clock : PtpClock;
        part power : PowerSupply;
        part nic : Nic {
            doc /* The shaper applies to each port. */
        }
        part stack : HostStack;
        part processor[0..1] : Processor {
            doc /* Its CPU and RAM; absent: not simulated. */
        }
        part egress : EgressPort;
        part otherClocks[0..*] : PtpClock {
            doc /* Further clocks, each tied to a port. */
        }
        ref :>> localClock = clock;
        port eth : EthPort;
        port otherPorts[0..*] : EthPort {
            doc /* Further Ethernet ports. The station does not forward between its ports. */
        }
    }

    attribute def ReleaseSpec {
        doc /* Frame release relative to the node's localClock (so sync quality moves the bursts). */
        attribute period : DurationValue[0..1] {
            doc /* No library default: a stream without a period is not simulated (with a warning). */
        }
        attribute phase : DurationValue default 0.0 [s] {
            doc /* Offset within period; equal phases = coherent bursts. */
        }
        attribute activeFraction : Real default 0.9 {
            doc /* E.g. 0.9 = data spread over 90 % of the slot. */
        }
        attribute pattern : TxPattern default TxPattern::perLineBurst;
        attribute linesPerFrame : Natural default 1;
    }

    attribute def PacketizationSpec {
        doc /* Datagrams larger than mtu - ip/udp headers are IP-fragmented. */
        attribute ipVersion : IpVersion default IpVersion::ipv4;
        attribute mtu : StorageCapacityValue default 1500.0 [B];
        attribute udpPayloadPerDatagram : StorageCapacityValue default 1472.0 [B];
        attribute vlanTagged : Boolean default true;
        attribute vid : Natural[0..1];
        attribute pcp : Natural default 0;
        attribute dscp : Natural default 0;
    }

    abstract flow def Stream {
        doc /* A periodic application stream from one talker to one or more listeners. */
        attribute criticality : Criticality default Criticality::bestEffort;
        attribute deadline : DurationValue[0..1] {
            doc /* Per datagram: its release -> its last byte delivered. */
        }
        attribute release : ReleaseSpec[0..1] {
            doc /*
                absent: the talker's release (a sensor's), else the library default. A value given here
                replaces the talker's whole release.
            */
        }
        attribute packetization : PacketizationSpec[0..1] {
            doc /* Absent: the talker's packetization (a sensor's), else the library default. */
        }
        attribute bytesPerFrame : StorageCapacityValue[0..1] {
            doc /* Absent: the talker's average data rate / frame rate / 8. */
        }
        attribute minBytesPerFrame : StorageCapacityValue[0..1] {
            doc /*
                With `maxBytesPerFrame`, in place of `bytesPerFrame`: the size of every frame is drawn
                anew, evenly from the smallest to the largest.
            */
        }
        attribute maxBytesPerFrame : StorageCapacityValue[0..1];
        attribute group : String[0..1] {
            doc /* Multicast group: a talker's streams with the same group are sent once. */
        }
        attribute groupMac : String[0..1];
        attribute udpMulticast : String[0..1] {
            doc /* Explicit IPv4 multicast address and UDP destination port. */
        }
        attribute broadcast : Boolean default false {
            doc /* Sent to ff:ff:ff:ff:ff:ff and flooded by every bridge. */
        }
        attribute joinAt : DurationValue[0..1] {
            doc /*
                The listener joins the group at this time, not at the start. A switch in the network
                must have `MulticastControl`.
            */
        }
        attribute leaveAt : DurationValue[0..1] {
            doc /* The listener leaves the group at this time. */
        }
    }

    part def NetworkedSensor :> EndStation {
        doc /* Scanning sensor: avgDataRate at frameRate, spread over release.activeFraction. */
        attribute frameRate : FrequencyValue[0..1];
        attribute avgDataRate : BinaryDigitRateValue[0..1];
        attribute release : ReleaseSpec;
        attribute packetization : PacketizationSpec;
    }

    part def ControlEcu :> EndStation {
        doc /* Consumes sensor streams and drives actuators. May also host the grandmaster. */
        attribute cores : Natural[0..1] {
            doc /* Cores of its `processor`. */
        }
    }

    part def Mcu :> EndStation {
        attribute cores : Natural[0..1] {
            doc /* Cores of its `processor`. */
        }
    }

    part def Actuator :> EndStation {
        attribute commandTimeout : DurationValue[0..1] {
            doc /* Safe-state if no fresh command. */
        }
        attribute responseTime : DurationValue[0..1];
    }

    part def ControlLoop {
        doc /* Sensor -> network -> controller -> network -> actuator -> plant -> sensor. */
        attribute samplePeriod : DurationValue[0..1];
        attribute executionModel : ExecutionModel default ExecutionModel::eventTriggered;
        attribute delayCompensation : Boolean default false {
            doc /* Use UdpDatagram.releaseTimestamp. */
        }
        attribute maxInputAge : DurationValue[0..1] {
            doc /* Older inputs count as stale. */
        }
        ref controller[0..1] : ControlEcu;
        ref inputs[0..*] : NetworkedSensor;
        ref outputs[0..*] : Actuator;
    }

    enum def FrameSyncKind {
        enum freeRunning;
        enum domainClock;
        enum externalSync;
    }

    attribute def FrameSync {
        doc /* How a camera or periodic ECU pipeline schedules its frame ticks. */
        attribute kind : FrameSyncKind default FrameSyncKind::freeRunning;
        attribute domain : String[0..1];
    }

    part def MipiChannel {
        doc /* A MIPI CSI-2 camera channel into an ECU port. */
        attribute camera : String default "";
        attribute inputPort : String default "";
        attribute virtualChannel : Natural default 0;
        attribute lanes : Natural default 1;
        attribute laneRate : BinaryDigitRateValue default 0.0 [bit/s];
        attribute frameRate : FrequencyValue default 0.0 [Hz];
        attribute phase : DurationValue default 0.0 [s];
        attribute activeFraction : Real default 0.8;
        attribute bytesPerFrame : StorageCapacityValue default 0.0 [B];
        attribute rxFifo : StorageCapacityValue[0..1];
        attribute sync : FrameSync;
        attribute driftPpm : Real[0..1];
        ref ecu[0..1] : EndStation;
    }

    enum def PipelineInputKind {
        enum mipiChannel;
        enum ethStream;
    }

    attribute def PipelineInput {
        doc /* An input source sampled by a periodic ECU processing pipeline. */
        attribute kind : PipelineInputKind default PipelineInputKind::mipiChannel;
        attribute channel : String[0..1];
        attribute stream : String[0..1];
    }

    enum def PipelineTriggerKind {
        enum mipiChannel;
        enum ethStream;
        enum periodic;
    }

    attribute def PipelineTrigger {
        doc /* What triggers a reactive or periodic ECU processing pipeline. */
        attribute kind : PipelineTriggerKind default PipelineTriggerKind::mipiChannel;
        attribute channel : String[0..1];
        attribute stream : String[0..1];
        attribute frameRate : FrequencyValue[0..1];
        attribute phase : DurationValue[0..1];
        attribute sync : FrameSync[0..1];
        attribute inputs : PipelineInput[0..*];
        attribute requireFreshInput : Boolean[0..1];
    }

    part def Pipeline {
        doc /* A reactive or periodic ECU processing pipeline: trigger -> processing delay -> Ethernet egress streams. */
        attribute trigger : PipelineTrigger;
        attribute processingDelay : DurationDistribution;
        attribute decimation : Natural default 1;
        attribute maxInFlight : Natural[0..1];
        attribute emits : String[0..*];
        ref ecu[0..1] : EndStation;
    }

    part def DiscoveryTiming {
        doc /* When SOME/IP service discovery sends its messages, and how long they count. */
        attribute initialDelayMin : DurationValue default 0.01 [s] {
            doc /*
                INITIAL_DELAY: before the first message a node waits for a random time between these
                two, so that nodes that start together do not send together.
            */
        }
        attribute initialDelayMax : DurationValue default 0.1 [s];
        attribute repetitionsBaseDelay : DurationValue default 0.1 [s] {
            doc /* REPETITIONS_BASE_DELAY: the wait before the first repetition. It doubles each time. */
        }
        attribute repetitionsMax : Natural default 3 {
            doc /* REPETITIONS_MAX: how often the first message is repeated. */
        }
        attribute cyclicOfferDelay : DurationValue default 1.0 [s] {
            doc /* CYCLIC_OFFER_DELAY: between two offers after the repetitions. */
        }
        attribute requestResponseDelayMin : DurationValue default 0.0 [s] {
            doc /*
                REQUEST_RESPONSE_DELAY: a random time between these two before the answer to a
                multicast message.
            */
        }
        attribute requestResponseDelayMax : DurationValue default 0.05 [s];
        attribute timeToLive : DurationValue default 3.0 [s] {
            doc /*
                How long an offer and a subscription count unless they are renewed (whole seconds on
                the wire).
            */
        }
    }

    part def SomeIpService {
        doc /*
            A SOME/IP service with one group of events. Its events are streams of the server; every
            listener of one of them is a client. The clients find the service and subscribe to it, and
            the server sends a client its events only while it is subscribed.
        */
        attribute events : String[0..*] {
            doc /* The streams that are its events, by name. */
        }
        attribute serviceId : Natural default 1;
        attribute instanceId : Natural default 1;
        attribute majorVersion : Natural default 1;
        attribute eventgroupId : Natural default 1;
        attribute readyTime : DurationValue default 0.0 [s] {
            doc /* From when the server runs until its application offers the service. */
        }
        attribute withdrawnAt : DurationValue[0..1] {
            doc /*
                The simulation time at which the server withdraws the service (StopOffer); absent:
                never.
            */
        }
        attribute udpMulticast : String[0..1] {
            doc /* The multicast address and port of service discovery; absent: 224.224.224.245:30490. */
        }
        ref server[0..1] : EndStation;
        part timing : DiscoveryTiming;
    }

    item def DiscoveryStart {
        doc /* The node runs and its link is up: service discovery begins. */
    }

    item def DiscoveryStop {
        doc /* The node or its link has gone, or the server withdraws the service. */
    }

    item def OfferReceived {
        doc /* The server offers the service. */
    }

    item def StopOfferReceived {
        doc /* The server no longer offers the service. */
    }

    item def SubscribeReceived {
        doc /* A client asks for the events, or goes on asking for them. */
    }

    item def OfferEnded {
        doc /* The server no longer offers the service, so nobody is subscribed to it. */
    }

    part def ServiceOffer {
        doc /* A service as its server offers it. */
        attribute wait : DurationValue default 0.0 [s] {
            doc /* The initial delay that was drawn for this start. */
        }
        attribute delay : DurationValue default 0.0 [s] {
            doc /* From the last message to the next one. */
        }
        attribute repetitions : Natural default 0 {
            doc /* Repetitions sent since the first offer. */
        }
        attribute sent : Natural default 0 {
            doc /* Offers sent in all. */
        }
        part timing : DiscoveryTiming;
        exhibit state offerState : OfferState;
    }

    action def WaitToOffer {
        inout offer : ServiceOffer;
        assign offer.delay := offer.wait;
        then assign offer.repetitions := 0;
    }

    action def OfferFirst {
        inout offer : ServiceOffer;
        doc /* The first offer; the repetitions follow. */
        assign offer.sent := offer.sent + 1;
        then assign offer.delay := offer.timing.repetitionsBaseDelay;
    }

    action def OfferAgain {
        inout offer : ServiceOffer;
        assign offer.sent := offer.sent + 1;
        then assign offer.repetitions := offer.repetitions + 1;
        then assign offer.delay := offer.delay * 2.0;
    }

    action def OfferCyclically {
        inout offer : ServiceOffer;
        assign offer.sent := offer.sent + 1;
        then assign offer.delay := offer.timing.cyclicOfferDelay;
    }

    state def OfferState {
        doc /* The phases of a server (AUTOSAR SOME/IP-SD, 5.1.4). */
        ref part target : ServiceOffer;
        entry;
        then down;
        state down {
            doc /* Not ready: the node, its link or the service is not there. */
        }
        state initialWait;
        state repetition;
        state main;
        transition first down accept payload : DiscoveryStart do action waitToOffer : WaitToOffer {
            inout offer = target;
        } then initialWait;
        transition first initialWait accept DiscoveryStop then down;
        transition first initialWait accept after target.delay if target.repetitions < target.timing.repetitionsMax do action offerFirst : OfferFirst {
            inout offer = target;
        } then repetition;
        transition first initialWait accept after target.delay if target.repetitions >= target.timing.repetitionsMax do action offerCyclically : OfferCyclically {
            inout offer = target;
        } then main;
        transition first repetition accept DiscoveryStop then down;
        transition first repetition accept after target.delay if target.repetitions + 1 < target.timing.repetitionsMax do action offerAgain : OfferAgain {
            inout offer = target;
        } then repetition;
        transition first repetition accept after target.delay if target.repetitions + 1 >= target.timing.repetitionsMax do action offerCyclically : OfferCyclically {
            inout offer = target;
        } then main;
        transition first main accept DiscoveryStop then down;
        transition first main accept after target.delay do action offerCyclically : OfferCyclically {
            inout offer = target;
        } then main;
    }

    part def ServiceSearch {
        doc /* A client's search for a service. */
        attribute wait : DurationValue default 0.0 [s] {
            doc /* The initial delay that was drawn for this start. */
        }
        attribute delay : DurationValue default 0.0 [s] {
            doc /* From the last message to the next one; once found, how long the offer still counts. */
        }
        attribute repetitions : Natural default 0 {
            doc /* Repetitions sent since the first find. */
        }
        attribute sent : Natural default 0 {
            doc /* Finds sent in all. */
        }
        part timing : DiscoveryTiming;
        exhibit state searchState : SearchState;
    }

    action def WaitToFind {
        inout search : ServiceSearch;
        doc /* At the start, and again when an offer has run out. */
        assign search.delay := search.wait;
        then assign search.repetitions := 0;
    }

    action def FindFirst {
        inout search : ServiceSearch;
        doc /* The first find; the repetitions follow. */
        assign search.sent := search.sent + 1;
        then assign search.delay := search.timing.repetitionsBaseDelay;
    }

    action def FindAgain {
        inout search : ServiceSearch;
        assign search.sent := search.sent + 1;
        then assign search.repetitions := search.repetitions + 1;
        then assign search.delay := search.delay * 2.0;
    }

    action def CountOnOffer {
        inout search : ServiceSearch;
        assign search.delay := search.timing.timeToLive;
    }

    state def SearchState {
        doc /* The phases of a client (AUTOSAR SOME/IP-SD, 5.1.4). */
        ref part target : ServiceSearch;
        entry;
        then down;
        state down {
            doc /* The node or its link is not there. */
        }
        state initialWait;
        state repetition;
        state listening {
            doc /* It has asked often enough and waits for an offer. */
        }
        state found;
        transition first down accept payload : DiscoveryStart do action waitToFind : WaitToFind {
            inout search = target;
        } then initialWait;
        transition first initialWait accept DiscoveryStop then down;
        transition first initialWait accept payload : OfferReceived do action countOnOffer : CountOnOffer {
            inout search = target;
        } then found;
        transition first initialWait accept after target.delay if target.repetitions < target.timing.repetitionsMax do action findFirst : FindFirst {
            inout search = target;
        } then repetition;
        transition first initialWait accept after target.delay if target.repetitions >= target.timing.repetitionsMax do action findFirst : FindFirst {
            inout search = target;
        } then listening;
        transition first repetition accept DiscoveryStop then down;
        transition first repetition accept payload : OfferReceived do action countOnOffer : CountOnOffer {
            inout search = target;
        } then found;
        transition first repetition accept StopOfferReceived then listening;
        transition first repetition accept after target.delay if target.repetitions + 1 < target.timing.repetitionsMax do action findAgain : FindAgain {
            inout search = target;
        } then repetition;
        transition first repetition accept after target.delay if target.repetitions + 1 >= target.timing.repetitionsMax do action findAgain : FindAgain {
            inout search = target;
        } then listening;
        transition first listening accept DiscoveryStop then down;
        transition first listening accept payload : OfferReceived do action countOnOffer : CountOnOffer {
            inout search = target;
        } then found;
        transition first found accept DiscoveryStop then down;
        transition first found accept payload : OfferReceived do action countOnOffer : CountOnOffer {
            inout search = target;
        } then found;
        transition first found accept StopOfferReceived then listening;
        transition first found accept after target.delay do action waitToFind : WaitToFind {
            inout search = target;
        } then initialWait;
    }

    part def Subscription {
        doc /* What a server knows of one client. */
        attribute timeToLive : DurationValue default 0.0 [s] {
            doc /* How long it counts unless the client renews it. */
        }
        exhibit state subscriptionState : SubscriptionState;
    }

    state def SubscriptionState {
        doc /* Whether the server sends a client its events. */
        ref part target : Subscription;
        entry;
        then notSubscribed;
        state notSubscribed;
        state subscribed;
        transition first notSubscribed accept SubscribeReceived then subscribed;
        transition first subscribed accept SubscribeReceived then subscribed;
        transition first subscribed accept OfferEnded then notSubscribed;
        transition first subscribed accept after target.timeToLive then notSubscribed;
    }

    part def SimulationConfig {
        doc /* Run control. Everything is overridable from the CLI with --set path=value. */
        attribute duration : DurationValue default 1.0 [s];
        attribute warmup : DurationValue default 0.0 [s];
        attribute seed : Natural default 1;
        attribute traceLevel : TraceLevel default TraceLevel::events;
        attribute traceSampleInterval : DurationValue default 0.001 [s];
        attribute replications : Natural default 1;
        attribute captureFrames : Boolean default false;
        attribute sweep : SweepAxis[0..*];
    }

    part def Environment {
        doc /* The surroundings of the network. */
        attribute ambientCelsius : Real default 25.0 {
            doc /* Air temperature in degrees Celsius. */
        }
    }

    attribute def Draft {
        doc /* A value or part that is a placeholder until the modeller fills it in. */
        attribute path : String default "" {
            doc /* Model path of the drafted value (`cam.eth.linkSpeed`). */
        }
        attribute assumed : String default "" {
            doc /* The value assumed, as text. */
        }
        attribute note : String default "" {
            doc /* Why, or what the modeller should decide. */
        }
    }

    part def L2Forwarding {
        doc /* VLAN-aware unicast forwarding of a bridge: its tables. */
        attribute vlans : VlanEntry[0..*];
        attribute egressTags : EgressTag[0..*] {
            doc /* Wire tagging of a VLAN's members; a member without an entry keeps the packet's tag. */
        }
        attribute pvids : PortVlan[0..*] {
            doc /* The VLAN of untagged and priority-tagged ingress; a port without one admits neither. */
        }
        attribute staticEntries : StaticMacEntry[0..*];
        attribute staticGroups : StaticGroupEntry[0..*];
        attribute ingressPriority : PortPriority[0..*];
        attribute ingressMeters : PortMeter[0..*];
        attribute mirrorEnvelopes : PortEnvelope[0..*];
        attribute floodUnknownUnicast : String[0..*] {
            doc /* Eligible egress ports for unknown unicast, still limited to VLAN members. */
        }
        attribute floodUnknownMulticast : String[0..*];
        attribute floodBroadcast : String[0..*];
        attribute learning : MacLearning[0..1];
    }

    attribute def VlanEntry {
        doc /* A VLAN's member ports and its forwarding database. VLAN 0: the untagged domain. */
        attribute vid : Natural default 0;
        attribute fid : Natural default 0;
        attribute ports : String[0..*];
    }

    attribute def EgressTag {
        attribute vid : Natural default 0;
        attribute onPort : String default "";
        attribute mode : VlanTagMode default VlanTagMode::tagged;
    }

    attribute def PortVlan {
        attribute onPort : String default "";
        attribute vid : Natural default 0;
    }

    attribute def PortPriority {
        doc /* The queue of each PCP of a port's tagged ingress, before the TCAM rules. */
        attribute onPort : String default "";
        attribute queues : Integer[8] default (-1, -1, -1, -1, -1, -1, -1, -1) {
            doc /* One per PCP; -1: no override. */
        }
        attribute includeDei : Boolean default false;
    }

    attribute def PortMeter {
        doc /* An ingress token bucket with an exact rational bit rate. */
        attribute onPort : String default "";
        attribute traffic : MeterTraffic default MeterTraffic::broadcast;
        attribute rateNumerator : BinaryDigitRateValue default 0 [bit/s];
        attribute rateDenominator : Natural default 1;
        attribute burst : StorageCapacityValue default 0 [B];
    }

    attribute def PortEnvelope {
        doc /* An eight-byte monitor envelope that replaces a VLAN tag on this port. */
        attribute onPort : String default "";
        attribute prefix : String default "" {
            doc /* The outer EtherType, two marker bytes and two control bytes. */
        }
    }

    attribute def AutomotiveGptpProfile :> GptpProfile {
        doc /* Automotive gPTP: fixed grandmaster and port roles, no Announce, no best-clock selection, ports asCapable from start-up. */
        attribute :>> bmcaEnabled default false;
        attribute :>> asCapableStatic default true;
    }

    attribute def StandardGptpProfile :> GptpProfile {
        doc /* IEEE 802.1AS: ports become asCapable from Pdelay. Announce and best-clock selection are not simulated (a warning says so). */
        attribute :>> bmcaEnabled default true;
        attribute :>> asCapableStatic default false;
    }

    attribute def GateControlEntry {
        attribute gateMask : Natural;
        attribute interval : DurationValue;
    }

    attribute def GateControlList {
        doc /* 802.1Qbv schedule, phase-locked to the gPTP domain time. */
        attribute baseTime : DurationValue;
        attribute cycleTime : DurationValue;
        attribute entries : GateControlEntry[1..*] ordered;
    }

    part def EgressQueue {
        attribute trafficClass : Natural;
        attribute capacity : StorageCapacityValue[0..1];
        attribute idleSlope : BinaryDigitRateValue[0..1];
        attribute occupancy : StorageCapacityValue;
    }

    abstract flow streams : Stream[0..*] nonunique;

    metadata def <stream> StreamMetadata :> SemanticMetadata {
        doc /* Lets models write `#stream flow ...` for a Stream usage. */
        ref :>> baseType = streams meta SysML::Usage;
    }

    item def UdpDatagram {
        attribute payload : StorageCapacityValue;
        attribute ipVersion : IpVersion;
        attribute frameIndex : Natural;
        attribute releaseTimestamp : DurationValue;
    }

    calc def SerializationTime {
        doc /* Wire time of one frame incl. preamble+SFD(8) and IFG(12). */
        in frameBytes : Real;
        in linkBitsPerSecond : Real;
        return : Real = (frameBytes + 20.0) * 8.0 / linkBitsPerSecond;
    }

    calc def ActiveRate {
        doc /* Instantaneous talker rate while active = avg rate / activeFraction. */
        in avgBitsPerSecond : Real;
        in activeFraction : Real;
        return : Real = avgBitsPerSecond / activeFraction;
    }

    calc def CoherentBurstDelay {
        doc /* Critical instant: n frames of equal size arrive together; the last waits (n-1) serializations. */
        in n : Natural;
        in frameSeconds : Real;
        return : Real = (n - 1) * frameSeconds;
    }

    calc def ResidenceCorrectionError {
        doc /* Residual gPTP error of a time-aware bridge = residence time * rate-ratio error. */
        in residenceSeconds : Real;
        in rateRatioErrorPpm : Real;
        return : Real = residenceSeconds * rateRatioErrorPpm * 1.0E-6;
    }

    requirement def SyncAccuracy {
        doc /* Every slave clock stays within maxOffset of the grandmaster after settleTime. */
        attribute maxOffset : DurationValue;
        attribute settleTime : DurationValue;
    }

    requirement def StreamDeadline {
        doc /* Every frame of the stream is delivered within its deadline; at most maxLossRatio lost. */
        attribute maxLossRatio : Real;
    }

    requirement def LoopPerformance {
        doc /* Closed-loop cost and input age stay bounded. */
        attribute maxIae : Real;
        attribute maxStaleInputs : Natural;
    }

    metadata def Probe {
        doc /* Marks an element whose internal state is traced; level overrides the global level. */
        attribute level : TraceLevel;
        attribute sampleInterval : DurationValue;
    }

    attribute def SweepAxis {
        doc /* One sweep dimension: a qualified feature path and its values (as text, parsed by type). */
        attribute featurePath : String;
        attribute values : String[1..*] ordered;
    }
}
