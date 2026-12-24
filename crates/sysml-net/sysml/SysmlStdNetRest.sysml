/*
 * What `SysmlStdNet` has beyond the Rust vocabulary (crates/sysml-net/src/net/vocabulary.rs):
 * formulas, requirement templates, metadata, and settings that are not simulated. A definition
 * that the vocabulary has too gets the features written here in addition.
 */
library package SysmlStdNet {
    private import ScalarValues::*;
    private import ISQ::*;
    private import SI::*;
    private import Time::*;
    private import Metaobjects::SemanticMetadata;

    enum def ServoState { enum unlocked; enum locking; enum locked; enum holdover; }

    part def ClockServo {
        attribute servoState : ServoState default ServoState::unlocked;
    }
    part def PtpClock :> Clock {
        /* A further clock of an end station: the name of the port it is tied to. */
        attribute ethPort : String[0..1];
    }
    part def GptpDomain {
        /* One time step; a list of them is `timeSteps`. */
        attribute timeStep : DurationValue[0..1];
        attribute timeStepAt : DurationValue default 0.0 [s];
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
        attribute expressQueueMask : Natural default 128;
        attribute gcl : GateControlList[0..1];
        part queues : EgressQueue[1..8];
    }
    part def Bridge {
        ref :>> localClock = clock;
    }
    part def EndStation {
        ref :>> localClock = clock;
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
    part def SimulationConfig {
        attribute replications : Natural default 1;
        attribute captureFrames : Boolean default false;
        attribute sweep : SweepAxis[0..*];
    }
}
