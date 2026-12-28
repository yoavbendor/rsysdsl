/*
 * NetSensorsRef - reference configuration "Baseline8" of the networked-sensor target system.
 * Smallest point of the target space: 8 sensors (2 of each rate class), 2 time-aware switches,
 * 2 ECUs, 1 actuator, one gPTP domain (P2P, static GM on ecu1).
 * Larger points (16/24/32 sensors, 1/2/4/6 switches, 1/2/4 ECUs) are generated with the
 * same shape by the `net-config` builder; every value below is a sweepable knob.
 * All phases are 0 on purpose: the coherent-burst worst case.
 */
package NetSensorsRef {
    private import ScalarValues::*;
    private import ISQ::*;
    private import SI::*;
    private import SysmlStdNet::*;

    doc /* Baseline8: coherent 10/20/30 fps sensors at 2/8/32/128 Mbit/s over 2 bridges. */

    // ---------------- sensor rate classes (data rate x frame rate) ----------------

    abstract part def SensorBase :> NetworkedSensor {
        attribute :>> release {
            :>> phase default 0.0 [s];
            :>> activeFraction default 0.9;
            :>> pattern default TxPattern::perLineBurst;
        }
        attribute :>> packetization {
            :>> ipVersion default IpVersion::ipv4;
            :>> mtu default 1500.0 [B];
            :>> vlanTagged default true;
            :>> pcp default 4;
            :>> dscp default 0;
        }
        part :>> clock {
            :>> timestampPoint default TimestampPoint::phy;
            :>> timestampResolution default 8.0E-9 [s];
            :>> nominalDriftPpm default 30.0;
        }
    }

    part def SensorA2M10 :> SensorBase {
        doc /* 2 Mbit/s at 10 fps, unfragmented 1472 B datagrams over 100BASE-T1. */
        :>> frameRate = 10.0 [Hz];
        :>> avgDataRate = 2.0E6 [bit/s];
        attribute :>> release { :>> period = 0.1 [s]; :>> linesPerFrame = 16; }
        attribute :>> packetization { :>> udpPayloadPerDatagram = 1472.0 [B]; }
        port :>> eth { :>> linkSpeed = 100.0E6 [bit/s]; }
    }
    part def SensorB8M20 :> SensorBase {
        doc /* 8 Mbit/s at 20 fps, IPv6, 8 KiB datagrams (IPv6 fragment header at the source). */
        :>> frameRate = 20.0 [Hz];
        :>> avgDataRate = 8.0E6 [bit/s];
        attribute :>> release { :>> period = 0.05 [s]; :>> linesPerFrame = 32; }
        attribute :>> packetization { :>> ipVersion = IpVersion::ipv6; :>> udpPayloadPerDatagram = 8192.0 [B]; }
        port :>> eth { :>> linkSpeed = 100.0E6 [bit/s]; }
    }
    part def SensorC32M30 :> SensorBase {
        doc /* 32 Mbit/s at 30 fps; control input. 1472 B datagrams. */
        :>> frameRate = 30.0 [Hz];
        :>> avgDataRate = 32.0E6 [bit/s];
        attribute :>> release { :>> period = 0.033333 [s]; :>> linesPerFrame = 64; }
        attribute :>> packetization { :>> udpPayloadPerDatagram = 1472.0 [B]; :>> pcp = 5; }
        port :>> eth { :>> linkSpeed = 1.0E9 [bit/s]; }
    }
    part def SensorD128M30 :> SensorBase {
        doc /* 128 Mbit/s at 30 fps, 63 KiB IPv4 datagrams (43 fragments each). */
        :>> frameRate = 30.0 [Hz];
        :>> avgDataRate = 128.0E6 [bit/s];
        attribute :>> release { :>> period = 0.033333 [s]; :>> linesPerFrame = 128; }
        attribute :>> packetization { :>> udpPayloadPerDatagram = 64000.0 [B]; }
        port :>> eth { :>> linkSpeed = 1.0E9 [bit/s]; }
    }

    // ---------------- infrastructure ----------------

    part def Tsn8PortBridge :> Bridge {
        doc /* 8-port 1 GbE time-aware bridge, strict priority, 8 queues, shared buffer. */
        :>> kind = BridgeKind::timeAware;
        :>> forwarding = ForwardingMode::storeAndForward;
        :>> sharedBuffer = 1.0E6 [B];
        port p1 :> ports; port p2 :> ports; port p3 :> ports; port p4 :> ports;
        port p5 :> ports; port p6 :> ports; port p7 :> ports; port p8 :> ports;
    }

    part def Ecu :> ControlEcu {
        :>> cores = 4;
        port :>> eth { :>> linkSpeed = 1.0E9 [bit/s]; }
    }

    part def SteeringActuator :> Actuator {
        :>> commandTimeout = 0.1 [s];
        :>> responseTime = 0.005 [s];
        port :>> eth { :>> linkSpeed = 100.0E6 [bit/s]; }
    }

    // ---------------- the configured system ----------------

    part baseline8 {
        doc /* One concrete configuration; the simulator and `net-check` take this part as input. */

        part a1 : SensorA2M10;    part b1 : SensorB8M20;    part c1 : SensorC32M30;    part d1 : SensorD128M30;
        part a2 : SensorA2M10;    part b2 : SensorB8M20;    part c2 : SensorC32M30;    part d2 : SensorD128M30;
        part sw1 : Tsn8PortBridge;
        part sw2 : Tsn8PortBridge;
        part ecu1 : Ecu { doc /* Grandmaster and sensor fusion. */ :>> isGrandmasterCapable = true; }
        part ecu2 : Ecu { doc /* Closed-loop controller. */ :>> isGrandmasterCapable = false; }
        part act1 : SteeringActuator;

        part gptp : GptpDomain {
            attribute :>> profile {
                :>> domainNumber = 0;
                :>> logSyncInterval = -3;
                :>> logPdelayReqInterval = 0;
                :>> logAnnounceInterval = 0;
                :>> syncReceiptTimeout = 3;
                :>> allowedLostResponses = 3;
                :>> neighborPropDelayThresh = 8.0E-7 [s];
                :>> bmcaEnabled = false;
                :>> twoStep = true;
                :>> ptpPcp = 7;
            }
            ref :>> grandmaster = ecu1.clock;
        }

        // cabling (propagation 5 ns/m; asymmetry left at 0 here, swept later)
        interface la1 : EthLink connect a1.eth to sw1.p1 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface lb1 : EthLink connect b1.eth to sw1.p2 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface lc1 : EthLink connect c1.eth to sw1.p3 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface ld1 : EthLink connect d1.eth to sw1.p4 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface le1 : EthLink connect ecu1.eth to sw1.p5 { attribute :>> propagationDelay = 1.0E-8 [s]; }
        interface la2 : EthLink connect a2.eth to sw2.p1 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface lb2 : EthLink connect b2.eth to sw2.p2 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface lc2 : EthLink connect c2.eth to sw2.p3 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface ld2 : EthLink connect d2.eth to sw2.p4 { attribute :>> propagationDelay = 2.5E-8 [s]; }
        interface le2 : EthLink connect ecu2.eth to sw2.p5 { attribute :>> propagationDelay = 1.0E-8 [s]; }
        interface lact : EthLink connect act1.eth to sw2.p6 { attribute :>> propagationDelay = 1.5E-8 [s]; }
        interface trunk : EthLink connect sw1.p8 to sw2.p8 { attribute :>> propagationDelay = 5.0E-8 [s]; }

        // streams (sensing -> ecu1 fusion; c1/c2 -> ecu2 control; ecu2 -> act1 commands)
        #stream flow sa1 of UdpDatagram from a1.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sb1 of UdpDatagram from b1.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sd1 of UdpDatagram from d1.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sa2 of UdpDatagram from a2.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sb2 of UdpDatagram from b2.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sd2 of UdpDatagram from d2.eth to ecu1.eth { :>> criticality = Criticality::sensing; :>> deadline = 0.02 [s]; }
        #stream flow sc1 of UdpDatagram from c1.eth to ecu2.eth { :>> criticality = Criticality::control; :>> deadline = 0.005 [s]; }
        #stream flow sc2 of UdpDatagram from c2.eth to ecu2.eth { :>> criticality = Criticality::control; :>> deadline = 0.005 [s]; }
        #stream flow cmd of UdpDatagram from ecu2.eth to act1.eth {
            :>> criticality = Criticality::control;
            :>> deadline = 0.001 [s];
            :>> bytesPerFrame = 64.0 [B];
            attribute :>> release { :>> period = 0.033333 [s]; :>> phase = 0.005 [s]; :>> pattern = TxPattern::singleBurst; }
            attribute :>> packetization { :>> pcp = 6; }
        }

        // stream -> path allocation (routing is explicit model content, not simulator magic)
        allocate sa1 to la1;  allocate sa1 to le1;
        allocate sa2 to la2;  allocate sa2 to trunk;  allocate sa2 to le1;
        allocate sc1 to lc1;  allocate sc1 to trunk;  allocate sc1 to le2;
        allocate sc2 to lc2;  allocate sc2 to le2;
        allocate cmd to le2;  allocate cmd to lact;

        part steering : ControlLoop {
            :>> samplePeriod = 0.033333 [s];
            :>> executionModel = ExecutionModel::timeTriggered;
            :>> delayCompensation = true;
            :>> maxInputAge = 0.05 [s];
            ref :>> controller = ecu2;
            ref :>> inputs = (c1, c2);
            ref :>> outputs = act1;
        }

        satisfy SyncWithin1us by gptp;
        satisfy ControlStreamsOnTime by steering;

        part sim : SimulationConfig {
            :>> duration = 10.0 [s];
            :>> warmup = 2.0 [s];
            :>> seed = 1;
            :>> replications = 20;
            :>> traceLevel = TraceLevel::full;
            :>> traceSampleInterval = 1.0E-4 [s];
            :>> captureFrames = false;
            attribute phases :> sweep { :>> featurePath = "baseline8.*.release.phase"; :>> values = ("coherent", "staggered"); }
            attribute pattern :> sweep { :>> featurePath = "baseline8.*.release.pattern"; :>> values = ("paced", "perLineBurst", "singleBurst"); }
            attribute bridges :> sweep { :>> featurePath = "baseline8.sw*.kind"; :>> values = ("timeAware", "transparent"); }
        }
    }

    requirement SyncWithin1us : SyncAccuracy {
        doc /* All slaves within 1 us of the grandmaster after 2 s, under full sensor load. */
        :>> maxOffset = 1.0E-6 [s];
        :>> settleTime = 2.0 [s];
    }
    requirement ControlStreamsOnTime : StreamDeadline {
        doc /* Control streams meet their deadline with at most 1e-6 frame loss. */
        :>> maxLossRatio = 1.0E-6;
    }
}

// A crate checks this model with the line sysml_checks!
