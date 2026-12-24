/*
 * SysmlStdNet - DRAFT domain library for time-synchronized, switched-Ethernet sensor networks
 * with closed-loop control (IEEE 802.1AS gPTP, IEEE 802.1Q TSN shaping, IPv4/IPv6 UDP).
 *
 * Status: shipped with crates/sysml-net (2026-12-07). Every knob the simulator reads has a
 * visible default here; models override with `:>> x = v` and the CLI with `--set path=v`.
 * Pure SysML v2: it uses only standard model-library and
 * semantic-metadata extension. It says WHAT a stream, clock, bridge or loop is. The DES/network
 * calculus engine in `sysml-sim` is ONE documented interpretation of it (see PLAN.md).
 *
 * Rule: every simulator parameter is an attribute here, so it appears in the emitted SysML.
 */
library package SysmlStdNet {
    private import ScalarValues::*;
    private import ISQ::*;
    private import SI::*;
    private import Time::*;
    private import Metaobjects::SemanticMetadata;

    doc /* Networked sensing, time sync and feedback control on a shared Ethernet substrate. */

    // =====================================================================================
    // 1. Enumerations (every option the simulator understands is named here)
    // =====================================================================================

    enum def Criticality {
        doc /* Traffic intent; drives default PCP mapping, monitors and the interference report. */
        enum sync;
        enum safety;
        enum control;
        enum sensing;
        enum management;
        enum bestEffort;
    }
    enum def IpVersion { enum ipv4; enum ipv6; }
    enum def TxPattern {
        doc /* How a sensor spreads one frame's datagrams over its active window. */
        enum paced;        // evenly spaced datagrams across activeFraction * period
        enum perLineBurst; // one back-to-back burst per scan line, lines evenly spaced
        enum singleBurst;  // whole frame back-to-back at frame start (worst case)
    }
    enum def TimestampPoint {
        doc /* Where event messages are timestamped; sets which delays gPTP can compensate. */
        enum phy;
        enum mac;
        enum software;
    }
    enum def BridgeKind {
        doc /* timeAware: 802.1AS relay with residence-time correction. transparent: plain switch (queueing becomes time error). */
        enum timeAware;
        enum transparent;
    }
    enum def ForwardingMode { enum storeAndForward; enum cutThrough; }
    enum def LoopProtection {
        doc /* A bridge's protection against layer-2 loops (spanning tree or ring protection). */
        enum none; enum stp; enum rstp; enum mstp; enum erps;
    }
    enum def ManagementEventKind {
        doc /* What a switch's management controller is told to do. */
        enum settingsUpdate;   // write switch tables, then save the settings to flash
        enum firmwareUpdate;   // write a new image to flash, then reboot
        enum reboot;
    }
    enum def UnknownMulticastAction {
        doc /* What a bridge does with a multicast frame its table has no entry for. */
        enum flood;   // to every port but the ingress (IGMP/MLD snooping off)
        enum drop;
    }
    enum def ShaperKind {
        enum strictPriority; // 802.1Q
        enum creditBased;    // 802.1Qav CBS
        enum timeAware;      // 802.1Qbv TAS (gate control list)
        enum asynchronous;   // 802.1Qcr ATS
    }
    enum def TimeSource {
        doc /* What keeps a grandmaster's time: its own oscillator, or an external reference such as GPS (true time). */
        enum oscillator; enum external;
    }
    enum def ServoState { enum unlocked; enum locking; enum locked; enum holdover; }
    enum def ExecutionModel {
        doc /* When a controller reads inputs and writes outputs. */
        enum eventTriggered;
        enum timeTriggered;
        enum logicalExecutionTime;
    }
    enum def TraceLevel { enum off; enum summary; enum events; enum full; }
    enum def DistributionKind { enum fixed; enum uniform; enum normal; enum exponential; enum empirical; }

    // =====================================================================================
    // 2. Stochastic parameters (not in the OMG libraries)
    // =====================================================================================

    attribute def DurationDistribution {
        doc /* A random duration; `fixed` uses only `mean`. Seeds come from SimulationConfig. */
        attribute kind : DistributionKind default DistributionKind::fixed;
        attribute mean : DurationValue default 0.0 [s];
        attribute spread : DurationValue default 0.0 [s]; // std-dev (normal) or half-width (uniform)
        attribute bound : DurationValue default 0.0 [s];  // hard upper bound used by worst-case analysis
    }

    // =====================================================================================
    // 3. Clocks and gPTP (IEEE 802.1AS, peer-to-peer delay mechanism)
    // =====================================================================================

    part def ClockServo {
        doc /* PI clock servo of a gPTP slave. `servoState` is exposed for observability. */
        attribute kp : Real default 0.7;                // fraction of the measured phase error removed per Sync
        attribute ki : Real default 0.4;                // frequency gain on the offset/interval slope
        attribute freqClampPpm : Real default 500.0;
        attribute maxFreqStepPpm : Real default 50.0;
        attribute stepThreshold : DurationValue default 1.0E-3 [s];   // offsets above this are stepped, not slewed
        attribute lockThreshold : DurationValue default 1.0E-6 [s];   // |offset| below this counts as locked
        attribute lockCount : Natural default 3;                     // consecutive in-threshold Syncs: locking -> locked
        attribute servoState : ServoState default ServoState::unlocked;
    }

    part def PtpClock :> Clock {
        doc /* Local oscillator plus gPTP servo. Each node redefines `localClock` to its PtpClock. */
        attribute nominalDriftPpm : Real default 25.0;            // |drift| bound; each clock draws its drift in +-bound from (seed, path)
        attribute driftWanderPpmPerS : Real default 0.0;          // random-walk intensity of the drift
        attribute initialOffset : DurationValue default 1.0E-3 [s]; // |offset| bound at t = 0, drawn like the drift
        attribute driftPpm : Real[0..1];                         // exact drift; when set it replaces the draw
        attribute startOffset : DurationValue[0..1];             // exact offset at t = 0; when set it replaces the draw
        attribute timestampResolution : DurationValue default 8.0E-9 [s];
        attribute timestampPoint : TimestampPoint default TimestampPoint::phy;
        attribute timestampJitter : DurationDistribution;
        part servo : ClockServo;
        attribute domains : String[0..*];                        // names of the GptpDomains it follows; absent: every domain that reaches its port
        attribute ethPort : String[0..1];                        // a further clock of an end station: the name of the port it is tied to
    }

    attribute def GptpProfile {
        doc /* How one gPTP domain runs: P2P (peer delay) mechanism, fixed grandmaster. Intervals are log2 seconds as in 802.1AS. */
        attribute domainNumber : Natural default 0;             // 0 to 127, different for every domain
        attribute logSyncInterval : Integer default -3;
        attribute logPdelayReqInterval : Integer default 0;
        attribute logAnnounceInterval : Integer default 0;
        attribute syncReceiptTimeout : Natural default 3;      // Sync intervals without a Sync before a slave enters holdover
        attribute allowedLostResponses : Natural default 3;
        attribute neighborPropDelayThresh : DurationValue default 8.0E-7 [s];
        attribute bmcaEnabled : Boolean default false;  // false = static grandmaster (automotive profile)
        attribute twoStep : Boolean default true;
        attribute asCapableStatic : Boolean default true; // automotive profile: ports are asCapable from start-up; false: 802.1AS asCapable from Pdelay
        attribute neighborRateRatioWindow : Natural default 8; // Pdelay exchanges the neighborRateRatio estimate spans
        attribute ptpPcp : Natural default 7;       // PCP/VLAN priority carried by gPTP frames (untagged -> port default)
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

    part def GptpDomain {
        doc /* One time domain. A system may hold several, each with its own profile and domainNumber; the lowest domainNumber is the main one. `grandmaster` names the GM clock. */
        attribute profile : GptpProfile;
        ref grandmaster : PtpClock;
        attribute timeSource : TimeSource default TimeSource::oscillator; // what keeps the grandmaster's time
        attribute timeStep : DurationValue[0..1];          // the grandmaster's time jumps by this (a GPS correction); absent: monotonic
        attribute timeStepAt : DurationValue default 0.0 [s]; // when it jumps
        attribute ptpEpoch : Real default 1767225637.0;    // PTP (TAI) seconds the GM reads at simulation start (2026-01-01 UTC)
        attribute currentUtcOffset : Integer default 37;  // TAI - UTC seconds; hosts stamp data in UTC
    }

    // =====================================================================================
    // 4. Physical network: ports, links, bridges, NICs
    // =====================================================================================

    port def EthPort {
        doc /* A full-duplex Ethernet MAC/PHY port. */
        attribute linkSpeed : BinaryDigitRateValue default 1.0E9 [bit/s]; // a link runs at the slower of its two ends
        attribute phyTxLatency : DurationValue default 0.0 [s];
        attribute phyRxLatency : DurationValue default 0.0 [s];
        // Addressing. Absent: derived from the model's structure, unique by construction
        // (MAC 02:00:<node>:00:<port>, IPv4 10.0.x.y, IPv6 fd00::<node>).
        attribute macAddress : String[0..1];             // "02:00:5e:10:00:01"
        attribute ipAddress : String[0..1];              // "192.168.1.10" or "fd00::10"
        attribute prefixLength : Natural[0..1];
        // VLAN membership: the VLANs this port carries; absent: its nativeVlan only.
        attribute vlans : Natural[0..*] ordered;
        attribute nativeVlan : Natural default 1;
        // Configuration checks this port may fail on purpose: ("mac_clash: <reason>", ...).
        attribute allow : String[0..*];
    }

    interface def EthLink {
        doc /* Full-duplex cable. `delayAsymmetry` is the uncompensable part for gPTP. */
        end port a : EthPort;
        end port b : EthPort;
        attribute propagationDelay : DurationValue default 2.5E-8 [s];
        attribute delayAsymmetry : DurationValue default 0.0 [s]; // a->b is propagationDelay + delayAsymmetry/2
        attribute bitErrorRate : Real default 0.0;
        attribute allow : String[0..*]; // checks this link may fail on purpose ("l2_loop: <reason>")
    }

    attribute def GateControlEntry {
        attribute gateMask : Natural;      // bit i = queue i open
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
        attribute capacity : StorageCapacityValue[0..1];  // absent: bounded only by the node's sharedBuffer
        attribute idleSlope : BinaryDigitRateValue[0..1]; // CBS only
        attribute occupancy : StorageCapacityValue;      // observed state
    }

    part def EgressPort {
        doc /* One egress port with up to 8 traffic-class queues. */
        attribute shaper : ShaperKind default ShaperKind::strictPriority;
        attribute pcpToQueue : Natural[8] ordered;       // absent: identity (PCP p -> queue p, queue 7 served first)
        attribute preemptionEnabled : Boolean default false;            // 802.1Qbu / 802.3br
        attribute expressQueueMask : Natural default 128;
        attribute gcl : GateControlList[0..1];
        part queues : EgressQueue[1..8];
    }

    part def ManagementEvent {
        doc /* Something a switch's controller does during the run (one after the other). */
        attribute kind : ManagementEventKind default ManagementEventKind::settingsUpdate;
        attribute atTime : DurationValue default 0.0 [s];             // simulation time
        attribute tableWrites : Natural default 0;                     // settingsUpdate: switch table entries to write
        attribute save : Boolean default true;                         // settingsUpdate: also write the settings to flash
        attribute imageSize : StorageCapacityValue default 262144.0 [B]; // firmwareUpdate
    }
    part def SwitchManagement {
        doc /* A switch's management controller: one CPU on an internal port of the switch core. It
             * runs the gPTP of every port and every domain, writes the switch tables, keeps the
             * settings in flash and updates itself. Timestamps are still taken at the ports; the
             * messages wait for this CPU, so the ports and clocks can disturb each other.
             * The default times are plausible, not from a data sheet: set your controller's.
             * Its events are parts: `part update : ManagementEvent { ... }`. */
        attribute internalPort : String default "port0";
        attribute linkSpeed : BinaryDigitRateValue default 100.0E6 [bit/s];
        attribute linkLatency : DurationValue default 5.0E-6 [s];      // front port to CPU, each way
        attribute portTag : StorageCapacityValue default 4.0 [B];      // names the front port of a frame
        attribute queueLimit : Natural default 32;                     // tasks waiting for the CPU; more are dropped
        attribute ptpFirst : Boolean default false;                    // take waiting gPTP work before the rest
        attribute ptpReceive : DurationDistribution { :>> mean default 20.0E-6 [s]; }   // CPU time per message
        attribute ptpTransmit : DurationDistribution { :>> mean default 20.0E-6 [s]; }  // CPU time per message
        attribute timestampRead : DurationDistribution { :>> mean default 50.0E-6 [s]; } // one timestamp over the register bus
        attribute servoUpdate : DurationDistribution { :>> mean default 20.0E-6 [s]; }
        attribute tableWrite : DurationDistribution { :>> mean default 100.0E-6 [s]; }  // one switch table entry
        attribute backgroundPeriod : DurationValue[0..1];              // other periodic work; absent: none
        attribute backgroundWork : DurationDistribution;
        attribute flashSector : StorageCapacityValue default 4096.0 [B];
        attribute flashSectorWrite : DurationDistribution { :>> mean default 45.0E-3 [s]; } // erase and program
        attribute flashBlocksCpu : Boolean default true;               // code runs from the same flash
        attribute settingsSize : StorageCapacityValue default 4096.0 [B];
        attribute bootTime : DurationValue default 0.2 [s];
        attribute bootResetsSwitch : Boolean default false;            // a reboot also stops forwarding and clears the tables
        attribute coldStart : Boolean default false;                   // the run starts with the CPU booting
    }

    part def Bridge {
        doc /* Switch. timeAware bridges correct gPTP for residence time; transparent ones do not.
             * A switch whose gPTP is run by a controller on an internal port adds
             * `part management : SwitchManagement { ... }`; without one gPTP costs no time. */
        attribute kind : BridgeKind default BridgeKind::timeAware;
        attribute forwarding : ForwardingMode default ForwardingMode::storeAndForward;
        attribute fabricLatency : DurationDistribution { :>> mean default 2.0E-6 [s]; }
        attribute sharedBuffer : StorageCapacityValue[0..1]; // absent: unlimited
        attribute multicastEntries : Natural[0..1]; // multicast forwarding table size; absent: unlimited
        attribute unknownMulticast : UnknownMulticastAction default UnknownMulticastAction::flood;
        attribute loopProtection : LoopProtection default LoopProtection::none; // not simulated; checked
        attribute allow : String[0..*]; // checks this bridge may fail on purpose ("l2_loop: <reason>")
        attribute parserDepth : StorageCapacityValue default 128.0 [B]; // how deep the classifier (TCAM) looks into a frame
        part clock : PtpClock;
        ref :>> localClock = clock;
        attribute isGrandmasterCapable : Boolean default false;
        port ports : EthPort[1..*];
        part egress : EgressPort[1..*];
    }

    part def Nic {
        attribute txQueues : Natural default 8;
        attribute interruptCoalescing : DurationValue default 0.0 [s];
        attribute hwTimestamping : Boolean default true;
        // Egress token-bucket shaper for data (gPTP is not shaped). Absent: line rate, so a
        // burst leaves back to back. Counted on the wire: frame + 20 B preamble and gap.
        attribute shapingRate : BinaryDigitRateValue[0..1];
        attribute shapingBurst : StorageCapacityValue default 1542.0 [B];
    }
    part def HostStack {
        doc /* Software path between application and NIC (IP stack, driver, scheduler). */
        attribute txProcessing : DurationDistribution;
        attribute rxProcessing : DurationDistribution;
        attribute reassemblyTimeout : DurationValue default 30.0 [s];     // IP fragment reassembly (Linux ipfrag_time)
        attribute reassemblyBuffer : StorageCapacityValue default 4194304.0 [B]; // Linux ipfrag_high_thresh
    }

    part def EndStation {
        doc /* Any network node with its own clock (sensor, ECU, actuator).
             * Further ports (`port eth1 : EthPort`) may have their own clocks: `part clock1 : PtpClock { :>> ethPort = "eth1"; }`.
             * Ports without one use `clock`. A station does not forward between its ports. */
        attribute timeDomain : String[0..1]; // name of the GptpDomain whose time its applications use; absent: the first (lowest domainNumber) that reaches it
        part clock : PtpClock;
        ref :>> localClock = clock;
        attribute isGrandmasterCapable : Boolean default false;
        part nic : Nic;
        part stack : HostStack;
        port eth : EthPort;
    }

    // =====================================================================================
    // 5. Traffic: streams, packetization, fragmentation
    // =====================================================================================

    attribute def ReleaseSpec {
        doc /* Frame release relative to the node's localClock (so sync quality moves the bursts). */
        attribute period : DurationValue;
        attribute phase : DurationValue default 0.0 [s];     // offset within period; equal phases = coherent bursts
        attribute activeFraction : Real default 0.9;     // e.g. 0.9 = data spread over 90 % of the slot
        attribute pattern : TxPattern default TxPattern::perLineBurst;
        attribute linesPerFrame : Natural default 1;
    }

    attribute def PacketizationSpec {
        doc /* Datagrams larger than mtu - ip/udp headers are IP-fragmented. */
        attribute ipVersion : IpVersion default IpVersion::ipv4;
        attribute mtu : StorageCapacityValue default 1500.0 [B];
        attribute udpPayloadPerDatagram : StorageCapacityValue default 1472.0 [B];
        attribute vlanTagged : Boolean default true;
        attribute pcp : Natural default 0;
        attribute dscp : Natural default 0;
    }

    abstract flow def Stream {
        doc /* A periodic application stream from one talker to one or more listeners. */
        attribute criticality : Criticality default Criticality::bestEffort;
        attribute release : ReleaseSpec;                // absent: the talker's release (sensors)
        attribute packetization : PacketizationSpec;    // absent: the talker's packetization (sensors)
        attribute bytesPerFrame : StorageCapacityValue[0..1]; // absent: talker avgDataRate / frameRate
        attribute deadline : DurationValue[0..1];   // per datagram: its release -> its last byte delivered
        attribute group : String[0..1];   // multicast group: a talker's streams with the same group are sent once
        attribute broadcast : Boolean default false; // sent to ff:ff:ff:ff:ff:ff and flooded by every bridge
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
        attribute releaseTimestamp : DurationValue; // gPTP time at release, carried for delay compensation
    }

    // =====================================================================================
    // 6. Applications: sensors, ECUs, actuators, control loops
    // =====================================================================================

    part def NetworkedSensor :> EndStation {
        doc /* Scanning sensor: avgDataRate at frameRate, spread over release.activeFraction. */
        attribute frameRate : FrequencyValue;
        attribute avgDataRate : BinaryDigitRateValue;
        attribute release : ReleaseSpec;
        attribute packetization : PacketizationSpec;
    }

    part def ControlEcu :> EndStation {
        doc /* Consumes sensor streams and drives actuators. May also host the grandmaster. */
        attribute cores : Natural;
    }

    part def Actuator :> EndStation {
        attribute commandTimeout : DurationValue;  // safe-state if no fresh command
        attribute responseTime : DurationValue;
    }

    part def ControlLoop {
        doc /* sensor -> network -> controller -> network -> actuator -> plant -> sensor. */
        attribute samplePeriod : DurationValue;
        attribute executionModel : ExecutionModel;
        attribute delayCompensation : Boolean;     // use UdpDatagram.releaseTimestamp
        attribute maxInputAge : DurationValue;     // older inputs count as stale
        ref controller : ControlEcu;
        ref inputs : NetworkedSensor[1..*];
        ref outputs : Actuator[1..*];
    }

    // =====================================================================================
    // 7. Static analysis formulas (interpreted by `rsysdsl net-check`)
    // =====================================================================================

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

    // =====================================================================================
    // 8. Requirements templates
    // =====================================================================================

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

    // =====================================================================================
    // 9. Observability and simulation configuration
    // =====================================================================================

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

    part def SimulationConfig {
        doc /* Run control. Everything is overridable from the CLI with --set path=value. */
        attribute duration : DurationValue default 1.0 [s];
        attribute warmup : DurationValue default 0.0 [s];
        attribute seed : Natural default 1;
        attribute replications : Natural default 1;
        attribute traceLevel : TraceLevel default TraceLevel::events;
        attribute traceSampleInterval : DurationValue default 1.0E-3 [s];
        attribute captureFrames : Boolean default false;        // pcapng export of every frame
        attribute sweep : SweepAxis[0..*];
    }
}
