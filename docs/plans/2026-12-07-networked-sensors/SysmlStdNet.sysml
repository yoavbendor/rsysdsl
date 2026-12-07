/*
 * SysmlStdNet - DRAFT domain library for time-synchronized, switched-Ethernet sensor networks
 * with closed-loop control (IEEE 802.1AS gPTP, IEEE 802.1Q TSN shaping, IPv4/IPv6 UDP).
 *
 * Status: design draft (2026-12-07). Pure SysML v2: it uses only standard model-library and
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
    enum def ShaperKind {
        enum strictPriority; // 802.1Q
        enum creditBased;    // 802.1Qav CBS
        enum timeAware;      // 802.1Qbv TAS (gate control list)
        enum asynchronous;   // 802.1Qcr ATS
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
        attribute kind : DistributionKind;
        attribute mean : DurationValue;
        attribute spread : DurationValue; // std-dev (normal) or half-width (uniform)
        attribute bound : DurationValue;  // hard upper bound used by worst-case analysis
    }

    // =====================================================================================
    // 3. Clocks and gPTP (IEEE 802.1AS, peer-to-peer delay mechanism)
    // =====================================================================================

    part def ClockServo {
        doc /* PI clock servo of a gPTP slave. `servoState` is exposed for observability. */
        attribute kp : Real;
        attribute ki : Real;
        attribute freqClampPpm : Real;
        attribute maxFreqStepPpm : Real;
        attribute stepThreshold : DurationValue;   // offsets above this are stepped, not slewed
        attribute lockThreshold : DurationValue;   // |offset| below this counts as locked
        attribute holdoverAfterMissedSyncs : Natural;
        attribute servoState : ServoState;
    }

    part def PtpClock :> Clock {
        doc /* Local oscillator plus gPTP servo. Each node redefines `localClock` to its PtpClock. */
        attribute nominalDriftPpm : Real;
        attribute driftWanderPpmPerS : Real;
        attribute initialOffset : DurationValue;
        attribute timestampResolution : DurationValue;
        attribute timestampPoint : TimestampPoint;
        attribute timestampJitter : DurationDistribution;
        part servo : ClockServo;
    }

    attribute def GptpProfile {
        doc /* One gPTP domain, P2P (peer delay) mechanism. Intervals are log2 seconds as in 802.1AS. */
        attribute domainNumber : Natural;
        attribute logSyncInterval : Integer;
        attribute logPdelayReqInterval : Integer;
        attribute logAnnounceInterval : Integer;
        attribute syncReceiptTimeout : Natural;
        attribute allowedLostResponses : Natural;
        attribute neighborPropDelayThresh : DurationValue;
        attribute bmcaEnabled : Boolean;  // false = static grandmaster (automotive profile)
        attribute twoStep : Boolean;
        attribute ptpPcp : Natural;       // PCP/VLAN priority carried by gPTP frames (untagged -> port default)
    }

    part def GptpDomain {
        doc /* The single shared time domain. `grandmaster` names the GM clock (static profile). */
        attribute profile : GptpProfile;
        ref grandmaster : PtpClock;
    }

    // =====================================================================================
    // 4. Physical network: ports, links, bridges, NICs
    // =====================================================================================

    port def EthPort {
        doc /* A full-duplex Ethernet MAC/PHY port. */
        attribute linkSpeed : BinaryDigitRateValue;
        attribute phyTxLatency : DurationValue;
        attribute phyRxLatency : DurationValue;
    }

    interface def EthLink {
        doc /* Full-duplex cable. `delayAsymmetry` is the uncompensable part for gPTP. */
        end port a : EthPort;
        end port b : EthPort;
        attribute propagationDelay : DurationValue;
        attribute delayAsymmetry : DurationValue;
        attribute bitErrorRate : Real;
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
        attribute capacity : StorageCapacityValue;
        attribute idleSlope : BinaryDigitRateValue[0..1]; // CBS only
        attribute occupancy : StorageCapacityValue;      // observed state
    }

    part def EgressPort {
        doc /* One egress port with up to 8 traffic-class queues. */
        attribute shaper : ShaperKind;
        attribute pcpToQueue : Natural[8] ordered;
        attribute preemptionEnabled : Boolean;            // 802.1Qbu / 802.3br
        attribute expressQueueMask : Natural;
        attribute gcl : GateControlList[0..1];
        part queues : EgressQueue[1..8];
    }

    part def Bridge {
        doc /* Switch. timeAware bridges correct gPTP for residence time; transparent ones do not. */
        attribute kind : BridgeKind;
        attribute forwarding : ForwardingMode;
        attribute fabricLatency : DurationDistribution;
        attribute sharedBuffer : StorageCapacityValue;
        part clock : PtpClock;
        ref :>> localClock = clock;
        port ports : EthPort[1..*];
        part egress : EgressPort[1..*];
    }

    part def Nic {
        attribute txQueues : Natural;
        attribute interruptCoalescing : DurationValue;
        attribute hwTimestamping : Boolean;
    }
    part def HostStack {
        doc /* Software path between application and NIC (IP stack, driver, scheduler). */
        attribute txProcessing : DurationDistribution;
        attribute rxProcessing : DurationDistribution;
        attribute reassemblyTimeout : DurationValue;     // IP fragment reassembly
        attribute reassemblyBuffer : StorageCapacityValue;
    }

    part def EndStation {
        doc /* Any network node with its own clock (sensor, ECU, actuator). */
        part clock : PtpClock;
        ref :>> localClock = clock;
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
        attribute phase : DurationValue;     // offset within period; equal phases = coherent bursts
        attribute activeFraction : Real;     // e.g. 0.9 = data spread over 90 % of the slot
        attribute pattern : TxPattern;
        attribute linesPerFrame : Natural;
    }

    attribute def PacketizationSpec {
        doc /* Datagrams larger than mtu - ip/udp headers are IP-fragmented. */
        attribute ipVersion : IpVersion;
        attribute mtu : StorageCapacityValue;
        attribute udpPayloadPerDatagram : StorageCapacityValue;
        attribute vlanTagged : Boolean;
        attribute pcp : Natural;
        attribute dscp : Natural;
    }

    abstract flow def Stream {
        doc /* A periodic application stream from one talker to one or more listeners. */
        attribute criticality : Criticality;
        attribute release : ReleaseSpec;
        attribute packetization : PacketizationSpec;
        attribute bytesPerFrame : StorageCapacityValue;
        attribute deadline : DurationValue;   // release-to-last-byte-delivered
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
        attribute isGrandmasterCapable : Boolean;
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
        attribute duration : DurationValue;
        attribute warmup : DurationValue;
        attribute seed : Natural;
        attribute replications : Natural;
        attribute traceLevel : TraceLevel;
        attribute traceSampleInterval : DurationValue;
        attribute captureFrames : Boolean;        // pcapng export of every frame
        attribute sweep : SweepAxis[0..*];
    }
}
