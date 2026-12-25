//! [`network!`](crate::network): a network whose structure rustc checks.
//!
//! Every node becomes a module and every port, TCAM rule and stream a type, so a name that does
//! not exist is rustc's own error, at the name, often with the one that was meant. The numbers go
//! through [`crate::rules`], the rules the simulator uses.

use super::{EthPort, NetNode};

/// Implemented by [`network!`](crate::network) for a port with a cable. A second cable in a port
/// is a second implementation, which rustc refuses.
#[diagnostic::on_unimplemented(
    message = "no cable is connected to port `{Self}`",
    label = "a stream starts or ends at this port, but `links` has no cable for it"
)]
pub trait OneCable {}

#[doc(hidden)]
pub const fn cabled<P: OneCable>() {}

/// `node` with the ports `names`: a bridge gets them all, another node its first port and the
/// others with their own clocks as the node has them. Ports that exist keep their settings.
#[doc(hidden)]
pub fn with_ports<N: NetNode>(mut node: N, names: &[&str]) -> N {
    use super::DeviceMut::{Actuator, Bridge, Ecu, Mcu, Sensor, Station};
    let port = |have: &[EthPort], name: &str| {
        let old = have.iter().find(|p| p.name == name).cloned();
        old.unwrap_or_else(|| EthPort::named(name))
    };
    let station = match node.device_mut() {
        Bridge(b) => {
            b.ports = names.iter().map(|n| port(&b.ports, n)).collect();
            return node;
        }
        Sensor(d) => &mut d.station,
        Ecu(d) => &mut d.station,
        Mcu(d) => &mut d.station,
        Actuator(d) => &mut d.station,
        Station(d) => d,
    };
    if let Some((first, others)) = names.split_first() {
        station.eth.name = (*first).into();
        let others = others.iter().map(|n| port(&station.other_ports, n));
        station.other_ports = others.collect();
    }
    node
}

#[doc(hidden)]
pub fn port_mut<'a, N: NetNode>(node: &'a mut N, name: &str) -> &'a mut EthPort {
    let (ports, _) = node.device_mut().ports_and_clock();
    let port = ports.into_iter().find(|p| p.name == name);
    port.expect("`with_ports` made it")
}

/// A function that builds a [`Network`](super::Network), whose structure rustc checks:
///
/// - a cable or stream end at a node or port that does not exist, two nodes, ports, rules, cables
///   or streams with one name, two cables in one port, a stream from a port without a cable;
/// - a TCAM rule, or an event of a switch's management controller, that names a port or rule the
///   switch does not have;
/// - a VLAN ID outside 1..=4094, a priority or queue outside 0..=7;
/// - and, as for any Rust model, a setting that does not exist or has the wrong type or unit.
///
/// ```
/// use sysml_net::net::{ms, ns, us, Seconds};
/// use sysml_net::net::{Bridge, Ecu, ManagementEventKind, RequirementKind, Sensor, TcamAction};
///
/// sysml_net::network! {
///     /// A camera, its switch and the ECU that uses it.
///     pub fn camera_network() -> Network = "zone";
///     nodes {
///         sw: Bridge [p1, p2, p3] {
///             port p1 vlans [10, 20];
///             port p2 vlans [10];
///             rule closed on [p3] {
///                 offset = 12;
///                 value = vec![0x81, 0x00];
///                 mask = vec![0xff, 0xff];
///                 action = TcamAction::Drop;
///             }
///             off [closed];
///             event close enables [closed] disables [] {
///                 kind = ManagementEventKind::SettingsUpdate;
///                 at_s = Seconds(2.0);
///             }
///         }
///         cam: Sensor [eth] { set { station.clock.drift_ppm = Some(35.0); } }
///         ecu: Ecu [eth0, eth1] {}
///     }
///     links {
///         camera: cam.eth <-> sw.p1 { propagation_delay_s = ns(50.0); }
///         trunk: ecu.eth0 <-> sw.p2 {}
///     }
///     streams {
///         video: cam.eth -> ecu.eth0 vlan 10 pcp 5 { deadline_s = Some(ms(5.0)); }
///     }
///     satisfy {
///         video_arrives: video = RequirementKind::StreamDeadline { max_loss_ratio: 0.0 };
///         clocks_agree: gptp = RequirementKind::SyncAccuracy {
///             max_offset_s: us(1.0),
///             settle_time_s: ms(500.0),
///         };
///     }
///     with |net| { net.sim.duration_s = Seconds(1.0); }
/// }
/// let net = camera_network();
/// assert_eq!(net.to_spec().unwrap().nodes.len(), 3);
/// println!("{}", net.to_sysml().unwrap());
/// ```
///
/// A requirement is satisfied by a stream, or by `gptp` for the accuracy of the clocks.
/// Each section but `nodes` may be left out. `set` and the other `{ .. }` hold assignments to the
/// node's, cable's, stream's or rule's own fields; `with` gets the finished network for the rest.
///
/// ```compile_fail,E0425
/// use sysml_net::net::{Bridge, Ecu};
/// sysml_net::network! {
///     pub fn typo() -> Network = "typo";
///     nodes { sw: Bridge [p1, p2] {} ecu: Ecu [eth] {} }
///     links { trunk: ecu.eth <-> sw.p3 {} } // cannot find type `p3` in module `sw`
/// }
/// ```
#[macro_export]
macro_rules! network {
    (
        $(#[$doc:meta])*
        $vis:vis fn $name:ident() -> Network = $system:literal;
        nodes { $(
            $node:ident : $ty:path [ $($port:ident),+ $(,)? ] {
                $( set { $($set:tt)* } )?
                $( port $vp:ident vlans [ $($vid:expr),+ $(,)? ] ; )*
                $( rule $rule:ident on [ $($on:ident),* $(,)? ] { $($rset:tt)* } )*
                $( off [ $($off:ident),* $(,)? ]; )?
                $( event $event:ident enables [ $($en:ident),* $(,)? ]
                    disables [ $($dis:ident),* $(,)? ] { $($eset:tt)* } )*
            }
        )+ }
        $( links { $(
            $link:ident : $an:ident . $ap:ident <-> $bn:ident . $bp:ident { $($lset:tt)* }
        )* } )?
        $( streams { $(
            $stream:ident : $tn:ident . $tp:ident -> $rn:ident . $rp:ident
                $( vlan $svid:literal )? $( pcp $pcp:literal )? { $($sset:tt)* }
        )* } )?
        $( satisfy { $( $req:ident : $by:ident = $kind:expr; )* } )?
        $( with |$net:ident| $rest:block )?
    ) => {
        $(#[$doc])*
        $vis fn $name() -> $crate::net::Network {
            // One module per node, with a type per port and per rule.
            $(
                #[allow(non_snake_case, non_camel_case_types, dead_code)]
                mod $node {
                    $( pub struct $port; )+
                    pub mod rules { $( pub struct $rule; )* }
                }
            )+
            #[allow(non_snake_case, non_camel_case_types, dead_code)]
            mod streams {
                /// What satisfies a requirement on the clocks; a stream cannot have this name.
                pub struct gptp;
                $( $( pub struct $stream; )* )?
            }
            #[allow(non_snake_case, non_camel_case_types, dead_code)]
            mod links { $( $( pub struct $link; )* )? }
            $( $(
                impl $crate::net::typed::OneCable for $an::$ap {}
                impl $crate::net::typed::OneCable for $bn::$bp {}
            )* )?
            $( $(
                const _: () = $crate::net::typed::cabled::<$tn::$tp>();
                const _: () = $crate::net::typed::cabled::<$rn::$rp>();
                $( const _: () = assert!($crate::rules::is_vlan_id($svid),
                    concat!("stream ", stringify!($stream), ": VLAN IDs are 1..=4094")); )?
                $( const _: () = assert!($crate::rules::is_queue($pcp),
                    concat!("stream ", stringify!($stream), ": priorities are 0..=7")); )?
            )* )?
            $(
                $(
                    $( const _: () = assert!($crate::rules::is_vlan_id($vid),
                        concat!(stringify!($node), ".", stringify!($vp), ": VLAN IDs are 1..=4094")); )+
                    const _: Option<$node::$vp> = None;
                )*
                $( $( const _: Option<$node::$on> = None; )* )*
                $( $( const _: Option<$node::rules::$off> = None; )* )?
                $(
                    $( const _: Option<$node::rules::$en> = None; )*
                    $( const _: Option<$node::rules::$dis> = None; )*
                )*
            )+
            $( $( const _: Option<streams::$by> = None; )* )?

            #[allow(unused_mut)]
            let mut net = $crate::net::Network::new($system);
            $(
                #[allow(unused_mut)]
                let mut node = $crate::net::typed::with_ports(
                    <$ty as ::std::default::Default>::default(), &[$(stringify!($port)),+]);
                $( $crate::network!(@set node; $($set)*); )?
                $(
                    let port = $crate::net::typed::port_mut(&mut node, stringify!($vp));
                    port.vlans = ::std::vec![$($vid),+];
                )*
                $({
                    let mut rule = $crate::net::TcamRule {
                        name: stringify!($rule).into(),
                        ingress_ports: ::std::vec![$(stringify!($on).into()),*],
                        ..::std::default::Default::default()
                    };
                    $crate::network!(@set rule; $($rset)*);
                    node.tcam.push(rule);
                })*
                $(
                    node.management.get_or_insert_with(::std::default::Default::default)
                        .inactive_rules = ::std::vec![$(stringify!($off).into()),*];
                )?
                $({
                    let mut event = $crate::net::ManagementEvent {
                        name: stringify!($event).into(),
                        enable_rules: ::std::vec![$(stringify!($en).into()),*],
                        disable_rules: ::std::vec![$(stringify!($dis).into()),*],
                        ..::std::default::Default::default()
                    };
                    $crate::network!(@set event; $($eset)*);
                    node.management.get_or_insert_with(::std::default::Default::default)
                        .events.push(event);
                })*
                net.add_node(stringify!($node), node);
            )+
            $( $({
                #[allow(unused_variables)]
                let link = net.connect(stringify!($link),
                    (stringify!($an), stringify!($ap)), (stringify!($bn), stringify!($bp)));
                $crate::network!(@set link; $($lset)*);
            })* )?
            $( $({
                #[allow(unused_variables)]
                let stream = net.stream(stringify!($stream),
                    concat!(stringify!($tn), ".", stringify!($tp)),
                    concat!(stringify!($rn), ".", stringify!($rp)));
                $crate::network!(@set stream; $($sset)*);
                $( let packets = stream.packetization
                    .get_or_insert_with(::std::default::Default::default);
                packets.vlan_tagged = true;
                packets.vid = Some($svid); )?
                $( let packets = stream.packetization
                    .get_or_insert_with(::std::default::Default::default);
                packets.vlan_tagged = true;
                packets.pcp = $pcp; )?
            })* )?
            $( $( net.satisfy(stringify!($req), stringify!($by), $kind); )* )?
            $( { let $net = &mut net; $rest } )?
            net
        }
    };
    (@set $to:ident; $( $($f:ident).+ = $v:expr; )*) => { $( $to.$($f).+ = $v; )* };
}
