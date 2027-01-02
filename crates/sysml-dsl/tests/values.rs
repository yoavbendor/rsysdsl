//! `values`: one Rust definition gives the SysML definition, and its objects go to SysML and
//! back unchanged.

use sysml_dsl::ir::values::{Body, Feature, Reader, RustLiteral, SysmlStruct};
use sysml_dsl::ir::{PackageMember, PartUsage};
use sysml_dsl::measures::{ms, us, BitsPerSecond, Bytes, Seconds};
use sysml_dsl::prelude::*;

/// A MAC address as SysML text.
mod mac {
    pub type Sysml = Option<String>;
    pub fn to_sysml(m: &Option<[u8; 2]>) -> Sysml {
        m.map(|m| format!("{:02x}:{:02x}", m[0], m[1]))
    }
    pub fn from_sysml(t: Sysml, warn: &mut dyn FnMut(&str)) -> Option<[u8; 2]> {
        let t = t?;
        let b: Vec<u8> = t
            .split(':')
            .filter_map(|p| u8::from_str_radix(p, 16).ok())
            .collect();
        let mac = <[u8; 2]>::try_from(b).ok();
        if mac.is_none() {
            warn(&format!("`{t}` is not an address"));
        }
        mac
    }
}

#[sysml::package(name = "Demo")]
#[sysml::import("ScalarValues::*")]
#[sysml::import("ISQ::*")]
#[sysml::import("SI::*")]
pub mod demo {
    use super::*;

    /// How it is dealt with.
    #[sysml::enum_def(values)]
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub enum Mode {
        #[default]
        StoreAndForward,
        CutThrough,
    }

    /// A delay.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Delay {
        #[sysml::attr(name = "mean")]
        pub mean_s: Seconds,
        #[sysml::attr(name = "spread", unit = "s")]
        pub spread_s: f64,
    }

    /// What a rule does.
    #[sysml::data]
    #[derive(Debug, Clone, PartialEq, Default)]
    pub enum Act {
        #[default]
        Count,
        SetPcp(#[sysml::attr(name = "pcp", dimensionless, max = 7)] u8),
        Forward {
            #[sysml::attr]
            port: String,
            #[sysml::attr(dimensionless)]
            queue: Option<u8>,
        },
    }

    /// One rule.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Rule {
        #[sysml::usage_name]
        pub name: String,
        /// Where it looks.
        #[sysml::attr(dimensionless, default = 12)]
        pub offset: u16,
        #[sysml::attr]
        pub act: Act,
    }

    #[sysml::port(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Eth {
        #[sysml::usage_name]
        pub name: String,
        #[sysml::attr(name = "linkSpeed", unit = "bit/s", default = 1e9)]
        pub speed_bps: f64,
        #[sysml::attr(dimensionless, max = 4094)]
        pub vlans: Vec<u16>,
        #[sysml::attr(with = mac)]
        pub mac: Option<[u8; 2]>,
        #[sysml::skip = "written by the run"]
        pub sent: u64,
    }

    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Node {
        #[sysml::attr(dimensionless, default = Some(3))]
        pub cores: Option<u32>,
        #[sysml::port]
        pub eth: Eth,
        #[sysml::port]
        pub others: Vec<Eth>,
    }

    /// A switch.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Switch {
        #[sysml::base]
        pub node: Node,
        #[sysml::attr]
        pub mode: Mode,
        #[sysml::attr(default = Delay { mean_s: us(2.0), ..Delay::default() })]
        pub delay: Delay,
        #[sysml::part]
        pub rules: Vec<Rule>,
        #[sysml::part]
        pub spare: Option<Rule>,
        #[sysml::attr(dimensionless)]
        pub weights: [u8; 3],
        /// The rule that decides first.
        #[sysml::reference(ty = Rule)]
        pub main_rule: Option<String>,
        #[sysml::reference(ty = Rule)]
        pub off: Vec<String>,
    }

    /// Has rules by default.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Ruled {
        #[sysml::part(default = vec![Rule { name: "drop".into(), ..Rule::default() }])]
        pub rules: Vec<Rule>,
    }

    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Rack {
        #[sysml::part]
        pub ruled: Ruled,
    }

    /// Its default has rules two levels down.
    #[sysml::part(values)]
    #[derive(Debug, Clone, PartialEq)]
    pub struct Room {
        #[sysml::part(default = Rack { ruled: Ruled { rules: vec![Rule::default(); 2] } })]
        pub rack: Rack,
    }
}
use demo::*;

fn text(model: &Model) -> String {
    sysml_emit::emit_model(model)
}

/// `v` as `part x : T { .. }` in SysML text, and what the text gives when read again.
fn round_trip<T: SysmlStruct>(v: &T) -> (String, T, Vec<String>) {
    let mut b = Body::default();
    v.write_features(&T::default(), &mut b);
    let mut part = PartUsage {
        name: Some("x".into()),
        type_names: vec![T::TYPE.into()],
        ..Default::default()
    };
    assert_eq!(b.extend_part(&mut part), Vec::<String>::new());
    let mut pkg = demo::sysml_package();
    pkg.members.push(PackageMember::PartUsage(part));
    let sysml = text(&Model::new(vec![pkg]));
    let audit = sysml_analyze::audit_model_with_stdlib(
        "demo",
        &sysml_lift::lift_sysml_units(&[("demo.sysml".into(), sysml.clone())]).model,
        None,
        None,
        true,
    );
    assert!(audit.validation_errors == 0, "{audit:#?}\n{sysml}");
    let lifted = sysml_lift::lift_sysml_units(&[("demo.sysml".into(), sysml.clone())]);
    assert!(
        lifted.parse_errors.is_empty() && lifted.unsupported.is_empty(),
        "{sysml}"
    );
    let ix = sysml_dsl::ir::values::Index::new(&lifted.model);
    let tree: Feature = ix.part_tree(ix.system_parts[0]);
    let is_a = |a: &str, b: &str| ix.is_a(a, b);
    let mut r = Reader::new(&is_a, "x");
    let mut out = T::default();
    out.read_features(&tree, &mut r);
    (sysml, out, r.warnings)
}

#[test]
fn the_definition_has_the_rust_defaults() {
    let sysml = text(&Model::new(vec![demo::sysml_package()]));
    for want in [
        "enum storeAndForward;",
        "attribute mean : DurationValue default 0.0 [s];",
        "attribute kind : ActKind default ActKind::count;",
        "attribute pcp : Natural[0..1];",
        "attribute queue : Natural[0..1];",
        "attribute linkSpeed : BinaryDigitRateValue default 1000000000.0 [bit/s];",
        "attribute vlans : Natural[0..*];",
        "attribute mac : String[0..1];",
        "port others[0..*] : Eth;",
        "part def Switch :> Node {",
        "attribute mode : Mode default Mode::storeAndForward;",
        "attribute :>> mean default 2E-6 [s];",
        "part spare[0..1] : Rule;",
        "attribute weights : Natural[3] default (0, 0, 0);",
        "ref off[0..*] : Rule;",
    ] {
        assert!(sysml.contains(want), "no `{want}` in\n{sysml}");
    }
}

#[test]
fn a_changed_object_goes_to_sysml_and_back() {
    assert_eq!(round_trip(&Switch::default()).1, {
        let mut s = Switch::default();
        s.node.eth.name = "eth".into();
        s
    });
    let mut s = Switch::default();
    s.node.cores = None;
    s.node.eth = Eth {
        name: "uplink".into(),
        mac: Some([2, 255]),
        ..Eth::default()
    };
    s.node.others = vec![
        Eth {
            name: "z".into(),
            vlans: vec![10, 20],
            ..Eth::default()
        },
        Eth {
            name: "a".into(),
            speed_bps: 1e8,
            ..Eth::default()
        },
    ];
    s.mode = Mode::CutThrough;
    s.delay.spread_s = 1.5e-7;
    s.weights = [1, 2, 3];
    s.rules = vec![
        Rule {
            name: "second".into(),
            act: Act::SetPcp(5),
            ..Rule::default()
        },
        Rule {
            name: "first".into(),
            offset: 14,
            act: Act::Forward {
                port: "a \"b\", c".into(),
                queue: Some(0),
            },
        },
        Rule {
            name: "third".into(),
            act: Act::Forward {
                port: "p1".into(),
                queue: None,
            },
            ..Rule::default()
        },
    ];
    s.main_rule = Some("first".into());
    s.off = vec!["second".into(), "first".into()];
    s.spare = Some(Rule {
        name: "spare".into(),
        ..Rule::default()
    });
    let (sysml, back, warnings) = round_trip(&s);
    assert_eq!(back, s, "{sysml}");
    assert_eq!(warnings, Vec::<String>::new());
    // The order of the rules is their order in the text, not that of their names.
    assert!(
        sysml.find("second : Rule").unwrap() < sysml.find("'first' : Rule").unwrap(),
        "{sysml}"
    );
}

/// The definition says `rules[0..*]`, so an object gives its rules also when they are the default.
#[test]
fn members_a_list_has_by_default_are_not_lost() {
    let other = Rule {
        name: "count".into(),
        offset: 3,
        ..Rule::default()
    };
    for rules in [Ruled::default().rules, vec![other], Vec::new()] {
        let ruled = Ruled { rules };
        let (sysml, back, warnings) = round_trip(&ruled);
        assert_eq!((back, warnings), (ruled.clone(), Vec::new()), "{sysml}");
        let rack = Rack { ruled };
        let (sysml, back, _) = round_trip(&rack);
        assert_eq!(back, rack, "{sysml}");
        let room = Room { rack };
        let (sysml, back, _) = round_trip(&room);
        assert_eq!(back, room, "{sysml}");
    }
}

#[test]
fn values_out_of_range_or_unreadable_are_reported() {
    let mut s = Switch::default();
    s.node.eth.vlans = vec![1];
    s.rules = vec![Rule {
        name: "r".into(),
        act: Act::SetPcp(9),
        ..Rule::default()
    }];
    let (_, back, warnings) = round_trip(&s);
    assert_eq!(back.rules[0].act, Act::SetPcp(7));
    assert_eq!(warnings, ["x.r.act.pcp: 9 is above 7; using 7"]);
}

#[test]
fn a_number_sysml_cannot_write_is_a_problem() {
    let mut s = Switch::default();
    s.node.eth.speed_bps = f64::NAN;
    let mut b = Body::default();
    s.write_features(&Switch::default(), &mut b);
    assert_eq!(
        b.problems,
        ["eth.linkSpeed: NaN is not a number SysML can write"]
    );
}

#[test]
fn rust_source_gives_what_differs_from_the_default() {
    let s = Switch {
        rules: vec![Rule {
            name: "r".into(),
            act: Act::SetPcp(3),
            ..Rule::default()
        }],
        ..Switch::default()
    };
    assert_eq!(
        s.rust(),
        "Switch {\n    rules: vec![Rule {\n        name: \"r\".into(),\n        act: Act::SetPcp(3),\n        ..Rule::default()\n    }],\n    ..Switch::default()\n}"
    );
}

/// The function whose number is short, or the type; always exactly the same value.
#[test]
fn rust_source_of_a_number_with_a_unit() {
    let times = [
        (0.0025, "ms(2.5)"),
        (60e-6, "us(60.0)"),
        (2.5e-8, "ns(25.0)"),
        (-8e-9, "ns(-8.0)"),
        (0.0, "Seconds(0.0)"),
        (30.0, "Seconds(30.0)"),
        (1.0 / 30.0, "Seconds(0.03333333333333333)"),
    ];
    for (value, want) in times {
        assert_eq!(Seconds(value).rust(), want);
    }
    assert_eq!(ms(2.5), Seconds(0.0025));
    assert_eq!(BitsPerSecond(2.5e9).rust(), "gbps(2.5)");
    assert_eq!(Some(Bytes(64_000.0)).rust(), "Some(Bytes(64000.0))");
}

/// The same in ordinary parts, whose objects stay Rust only.
#[sysml::package(name = "Plain")]
#[sysml::import("ScalarValues::*")]
pub mod plain {
    use super::*;

    #[sysml::enum_def]
    #[derive(Debug, Clone, Copy, PartialEq, Default)]
    pub enum Level {
        #[default]
        Low,
        High,
    }

    #[sysml::port]
    #[derive(Debug, Clone)]
    pub struct Plug {
        #[sysml::attr(dimensionless, default = 230.0)]
        pub volts: f64,
    }

    #[sysml::item]
    #[derive(Debug, Clone)]
    pub struct Parcel {
        #[sysml::attr(dimensionless, default = 4)]
        pub stamps: u8,
    }

    #[sysml::part]
    #[derive(Debug, Clone)]
    pub struct Strip {
        #[sysml::port]
        pub plugs: Vec<Plug>,
        #[sysml::attr(dimensionless)]
        pub ids: Vec<u16>,
        #[sysml::attr(dimensionless, default = Level::High)]
        pub level: Level,
    }
}

#[test]
fn port_and_item_defaults_reach_rust_and_lists_of_ports_compile() {
    assert_eq!(plain::Plug::default().volts, 230.0);
    assert_eq!(plain::Parcel::default().stamps, 4);
    assert_eq!(plain::Strip::default().level, plain::Level::High);
    let sysml = text(&Model::new(vec![plain::sysml_package()]));
    for want in ["port plugs[*] : Plug;", "attribute ids : Integer[*];"] {
        assert!(sysml.contains(want), "no `{want}` in\n{sysml}");
    }
}
