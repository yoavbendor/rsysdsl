//! Values of every kind of field as SysML and back: what is written, what is read, and what is
//! reported when a value has no SysML form.

use std::collections::BTreeMap;
use std::net::IpAddr;

use sysml_dsl::ir::values::{
    in_unit, reference, unit_of, Body, Decl, Feature, FeatureKind, Limited, Reader, RustLiteral,
    SysmlStruct, SysmlValue,
};
use sysml_dsl::ir::{AttributeUsage, PartUsage, PortUsage, Quantity};
use sysml_dsl::measures::Seconds;

const LENGTH: Decl = Decl {
    unit: Some("m"),
    ..field("length")
};

const fn field(name: &'static str) -> Decl {
    Decl {
        name,
        kind: FeatureKind::Attribute,
        ty: None,
        unit: None,
        doc: None,
        upper: None,
    }
}

const fn of_kind(name: &'static str, kind: FeatureKind) -> Decl {
    Decl {
        kind,
        ..field(name)
    }
}

/// `name = value [unit]` for every attribute, `name { .. }` for what has features of its own.
fn attributes(list: &[AttributeUsage]) -> Vec<String> {
    let line = |a: &AttributeUsage| {
        let name = a.name.clone().unwrap_or_else(|| a.redefines.join(","));
        let unit = a.unit.as_ref().map(|u| format!(" [{u}]"));
        let value = a.value.as_ref().map(|v| format!(" = {}", v.as_str()));
        let inner = attributes(&a.nested_attributes).join("; ");
        let inner = Some(inner).filter(|i| !i.is_empty());
        format!(
            "{name}{}{}{}",
            value.unwrap_or_default(),
            unit.unwrap_or_default(),
            inner.map(|i| format!(" {{ {i} }}")).unwrap_or_default()
        )
    };
    list.iter().map(line).collect()
}

fn written<T: SysmlValue>(v: &T, base: Option<&T>, d: &Decl) -> Body {
    let mut out = Body::default();
    v.write(base, d, &mut out);
    out
}

fn text<T: SysmlValue>(v: &T, base: Option<&T>, d: &Decl) -> String {
    let out = written(v, base, d);
    assert_eq!(out.problems, Vec::<String>::new());
    attributes(&out.attributes).join("; ")
}

fn declared<T: SysmlValue>(default: Option<&T>, d: &Decl) -> Body {
    let mut out = Body::default();
    T::declare(default, d, &mut out);
    out
}

/// An owner whose feature `name` has the value.
fn owner(name: &str, value: &str, unit: Option<&str>) -> Feature {
    let mut f = Feature::default();
    f.entry(name);
    assert!(f.set(name, value, unit));
    f
}

/// What a field that holds `v` holds after reading, and the warnings.
fn read<T: SysmlValue>(mut v: T, from: &Feature, d: &Decl) -> (T, Vec<String>) {
    let is_a = |a: &str, b: &str| a == b;
    let mut r = Reader::new(&is_a, "x");
    v.read(from, d, &[], &mut r);
    (v, r.warnings)
}

fn back<T: SysmlValue>(v: T, value: &str, unit: Option<&str>, d: &Decl) -> T {
    let (v, warnings) = read(v, &owner(d.name, value, unit), d);
    assert_eq!(warnings, Vec::<String>::new());
    v
}

#[test]
fn a_quantity_is_written_in_the_unit_of_its_field() {
    let m = |v| Quantity::new(v, "m");
    let km = |v| Quantity::new(v, "km");
    assert_eq!(text(&m(2.0), None, &LENGTH), "length = 2.0 [m]");
    assert_eq!(text(&km(2.0), None, &LENGTH), "length = 2000.0 [m]");
    // 1 km is not the 1 m of the default, and 1000 m are.
    assert_eq!(
        text(&km(1.0), Some(&m(1.0)), &LENGTH),
        "length = 1000.0 [m]"
    );
    assert_eq!(text(&km(1.0), Some(&m(1000.0)), &LENGTH), "");
    // Without a unit it is in that of the field.
    assert_eq!(
        text(&Quantity::new(3.0, ""), None, &LENGTH),
        "length = 3.0 [m]"
    );
    let mass = Quantity::new(3.0, "kg");
    let out = written(&mass, None, &LENGTH);
    assert!(out.attributes.is_empty());
    assert_eq!(out.problems, ["length: 3 [kg] is not a value in [m]"]);
    let out = declared(Some(&km(1.5)), &LENGTH);
    assert_eq!(attributes(&out.attributes), ["length = 1500.0 [m]"]);
    assert_eq!(
        attributes(&declared::<Quantity>(None, &LENGTH).attributes),
        ["length"]
    );
}

#[test]
fn a_quantity_is_read_in_the_unit_of_its_field() {
    let q = back(Quantity::new(0.0, ""), "2", Some("km"), &LENGTH);
    assert_eq!((q.value, q.unit), (2000.0, "m"));
    let q = back(Quantity::blank(), "2", Some("km"), &field("length"));
    assert_eq!((q.value, q.unit), (2000.0, ""));
}

#[test]
fn a_list_of_quantities() {
    let m = |v| Quantity::new(v, "m");
    let list = vec![m(1.0), Quantity::new(2.0, "km")];
    assert_eq!(text(&list, None, &LENGTH), "length = (1.0, 2000.0)");
    assert_eq!(text(&list, Some(&list), &LENGTH), "");
    let read: Vec<Quantity> = back(Vec::new(), "(1.0, 2000.0)", None, &LENGTH);
    assert_eq!(read, list);
    assert_eq!(read.iter().map(|q| q.unit).collect::<Vec<_>>(), ["m", "m"]);
    let out = declared(Some(&list), &LENGTH);
    assert_eq!(attributes(&out.attributes), ["length = (1.0, 2000.0)"]);
}

#[test]
fn a_list_of_one_has_no_brackets_and_items_may_hold_commas_and_quotes() {
    let d = field("names");
    let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(text(&vec![7u8], None, &d), "names = 7");
    for items in [
        list(&["a\", b", "c"]),
        list(&["it's, ok", "d"]),
        list(&["a\\", "b"]),
        list(&["one"]),
    ] {
        let out = written(&items, None, &d);
        let value = out.attributes[0].value.as_ref().unwrap().as_str();
        assert_eq!(
            back(Vec::<String>::new(), value, None, &d),
            items,
            "{value}"
        );
    }
}

#[test]
fn a_backslash_outside_quotes_does_not_join_two_paths() {
    let mut names: Vec<String> = Vec::new();
    reference::read(&mut names, &owner("r", r"(a\, b)", None), &field("r"));
    assert_eq!(names, ["a", "b"]);
}

#[test]
fn an_optional_value() {
    let d = field("n");
    assert_eq!(text(&None::<u8>, Some(&Some(3)), &d), "n = null");
    assert_eq!(back(Some(3u8), "null", None, &d), None);
    assert_eq!(back(None, "4", None, &d), Some(4u8));
    // A literal that could not be read is no value, and is reported.
    let (v, warnings) = read(Some(3u8), &owner("n", "many", None), &d);
    assert_eq!(v, None);
    assert_eq!(warnings, ["x.n: not a number: `many`"]);
}

#[test]
fn lists_in_lists_and_lists_with_gaps_are_problems() {
    let d = field("grid");
    let nested = vec![vec![1u8]];
    assert_eq!(
        written(&nested, None, &d).problems,
        ["grid: a list of lists"]
    );
    assert_eq!(
        declared(Some(&nested), &d).problems,
        ["grid: a list of lists"]
    );
    let rows = vec![[1u8, 2]];
    assert_eq!(written(&rows, None, &d).problems, ["grid: a list of lists"]);
    assert_eq!(
        declared(Some(&rows), &d).problems,
        ["grid: a list of lists"]
    );
    let gaps = vec![Some(1u8), None];
    let out = written(&gaps, None, &d);
    assert_eq!(out.problems, ["grid: a list with gaps has no SysML form"]);
    assert!(written(&vec![None::<u8>], None, &d).problems.is_empty());
    assert_eq!(attributes(&declared(Some(&gaps), &d).attributes), ["grid"]);
    // None of them is read: what the field holds stays.
    let from = owner("grid", "(1, 2)", None);
    assert_eq!(read(nested.clone(), &from, &d).0, nested);
    assert_eq!(read(rows.clone(), &from, &d).0, rows);
    assert_eq!(read(gaps.clone(), &from, &d).0, gaps);
}

#[test]
fn units_of_a_number() {
    let n = |value, unit, want| in_unit(value, unit, want);
    assert_eq!(n("5 [ms]", None, Some("s")), Ok(0.005));
    assert_eq!(n("5", Some(""), Some("s")), Ok(5.0));
    // Without a wanted unit: the SI unit, and bytes for a size.
    assert_eq!(n("5", Some("ms"), None), Ok(0.005));
    assert_eq!(n("2", Some("kB"), None), Ok(2000.0));
    assert!(n("20", Some("°C"), None).is_err());
    assert!(n("5", Some("kg"), Some("s")).is_err());
}

#[test]
fn the_unit_of_a_field_is_that_of_its_type_or_its_own() {
    assert_eq!(unit_of::<Seconds>(None), Some("s"));
    assert_eq!(unit_of::<Seconds>(Some("s")), Some("s"));
    assert_eq!(unit_of::<f64>(Some("m")), Some("m"));
    assert!(std::panic::catch_unwind(|| unit_of::<Seconds>(Some("ms"))).is_err());
}

// ---------------------------------------------------------------------------------------------
// The feature tree
// ---------------------------------------------------------------------------------------------

#[test]
fn an_overlay_adds_to_a_feature_and_keeps_what_it_does_not_say() {
    let mut f = Feature {
        subsets: vec!["ports".into()],
        ..Feature::default()
    };
    f.overlay(&Feature {
        is_port: true,
        is_part: true,
        is_collection: true,
        library: true,
        ..Feature::default()
    });
    f.overlay(&Feature::default());
    assert!(f.is_port && f.is_part && f.is_collection && f.library);
    assert_eq!(f.subsets, ["ports"]);
    f.overlay(&Feature {
        subsets: vec!["others".into()],
        ..Feature::default()
    });
    assert_eq!(f.subsets, ["others"]);
}

#[test]
fn features_of_an_overlay_come_after_the_own_ones_in_their_order() {
    let mut f = Feature::default();
    f.entry("z");
    let mut over = Feature::default();
    for name in ["y", "b", "a"] {
        over.entry(name);
    }
    f.overlay(&over);
    let mut names: Vec<_> = f.kids.iter().map(|(k, v)| (v.order, k.as_str())).collect();
    names.sort();
    assert_eq!(names, [(0, "z"), (1, "y"), (2, "b"), (3, "a")]);
}

#[test]
fn a_value_is_given_only_to_what_the_model_has() {
    let with = |change: fn(&mut Feature)| {
        let mut f = Feature::default();
        let kid = f.entry("p");
        kid.entry("x");
        change(kid);
        f.set("p.x", "1", None)
    };
    assert!(with(|_| {}));
    assert!(!with(|p| p.optional = true));
    assert!(with(|p| p.is_port = true));
    assert!(with(|p| p.is_collection = true));
    assert!(!with(|p| (p.is_port, p.is_collection) = (true, true)));
    let mut f = Feature::default();
    f.entry("p").optional = true;
    assert!(f.set("p", "1", None) && !f.kids["p"].optional);
    assert!(!f.set("q", "1", None));
}

#[test]
fn values_nothing_reads_are_listed_by_their_path() {
    let mut f = Feature::default();
    for (path, x) in [("a", "x"), ("a", "y"), ("b", "x")] {
        let kid = f.entry(path).entry(x);
        (kid.library, kid.redefined) = (true, true);
        kid.value = Some(("1".into(), None));
    }
    let unused = |f: &Feature| {
        let mut out = Vec::new();
        f.unused("m", &mut out);
        out
    };
    assert_eq!(unused(&f), ["m"]);
    f.used.set(true);
    assert_eq!(unused(&f), ["m.a", "m.b"]);
    f.kids["a"].used.set(true);
    f.raw("a.x");
    assert_eq!(unused(&f), ["m.a.y", "m.b"]);
    f.raw("a.y");
    f.raw("b");
    f.raw("b.x");
    assert_eq!(unused(&f), Vec::<String>::new());
}

// ---------------------------------------------------------------------------------------------
// What a body holds
// ---------------------------------------------------------------------------------------------

fn attribute(name: &str) -> AttributeUsage {
    AttributeUsage {
        name: Some(name.into()),
        ..AttributeUsage::default()
    }
}

#[test]
fn values_of_one_part_are_written_in_one_redefinition_of_it() {
    let mut out = Body::default();
    // A part of its own that redefines `eth` is not the place for them.
    out.parts.push(PartUsage {
        name: Some("uplink".into()),
        redefines: vec!["eth".into()],
        ..PartUsage::default()
    });
    for name in ["eth.speed", "cpu.cores", "eth.mtu"] {
        out.set(name, "1".into(), None);
    }
    let parts: Vec<_> = out
        .parts
        .iter()
        .map(|p| {
            (
                p.name.as_deref(),
                p.redefines.join(","),
                attributes(&p.attributes),
            )
        })
        .collect();
    let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(
        parts,
        [
            (Some("uplink"), "eth".to_string(), lines(&[])),
            (None, "eth".to_string(), lines(&["speed = 1", "mtu = 1"])),
            (None, "cpu".to_string(), lines(&["cores = 1"])),
        ]
    );
}

#[test]
fn a_body_takes_everything_of_another() {
    let mut out = Body::default();
    out.append(full_body("p"));
    assert_eq!(out.attributes[0].name.as_deref(), Some("a"));
    assert_eq!(out.parts[0].name.as_deref(), Some("inner"));
    assert_eq!(out.ports[0].name, "plug");
    assert_eq!(out.problems, ["p"]);
}

fn full_body(problem: &str) -> Body {
    Body {
        attributes: vec![attribute("a")],
        parts: vec![PartUsage {
            name: Some("inner".into()),
            ..PartUsage::default()
        }],
        ports: vec![plug()],
        problems: vec![problem.into()],
    }
}

fn plug() -> PortUsage {
    PortUsage {
        name: "plug".into(),
        type_name: "Plug".into(),
        type_is_inherited: false,
        conjugated: false,
        multiplicity: None,
        redefines: Vec::new(),
        doc: None,
        tbd: Vec::new(),
        attributes: Vec::new(),
        subsets: Vec::new(),
    }
}

/// A box that holds a part, a port or both.
#[derive(Debug, Clone, Default, PartialEq)]
struct Holder {
    name: String,
    part: bool,
    port: bool,
}

impl SysmlStruct for Holder {
    const TYPE: &'static str = "Holder";
    fn declare_features(_: &mut Body) {}
    fn write_features(&self, _: &Self, out: &mut Body) {
        let full = full_body("none");
        out.attributes.extend(full.attributes);
        if self.part {
            out.parts.extend(full.parts);
        }
        if self.port {
            out.ports.extend(full.ports);
        }
    }
    fn read_features(&mut self, _: &Feature, _: &mut Reader) {}
    fn usage_name(&self) -> Option<&str> {
        Some(&self.name)
    }
    fn set_usage_name(&mut self, name: &str) {
        self.name = name.into();
    }
}
sysml_dsl::ir::sysml_struct_value!(Holder);

fn holder(part: bool, port: bool) -> Holder {
    Holder {
        name: "h".into(),
        part,
        port,
    }
}

#[test]
fn a_part_keeps_its_attributes_parts_and_ports() {
    let d = of_kind("h", FeatureKind::Part);
    let both = holder(true, true);
    for (out, redefines) in [
        (written(&both, None, &d), vec!["h".to_string()]),
        (declared(Some(&both), &d), Vec::new()),
    ] {
        let part = &out.parts[0];
        assert_eq!(part.redefines, redefines);
        assert_eq!(part.attributes.len(), 1);
        assert_eq!(part.nested_parts[0].name.as_deref(), Some("inner"));
        assert_eq!(part.ports[0].name, "plug");
    }
}

#[test]
fn attributes_and_ports_cannot_hold_parts_or_ports() {
    for (kind, what) in [
        (
            FeatureKind::Attribute,
            "h: an attribute cannot hold parts or ports",
        ),
        (FeatureKind::Port, "h: a port cannot hold parts or ports"),
    ] {
        let d = of_kind("h", kind);
        for held in [holder(true, false), holder(false, true), holder(true, true)] {
            assert_eq!(written(&held, None, &d).problems, [what], "{held:?}");
        }
        assert_eq!(
            written(&holder(false, false), None, &d).problems,
            Vec::<String>::new()
        );
    }
}

#[test]
fn a_member_of_a_list_of_attributes_says_its_type() {
    let out = written(&vec![holder(false, false)], None, &field("all"));
    let member = &out.attributes[0];
    assert_eq!(member.name.as_deref(), Some("h"));
    assert_eq!(member.type_name.as_deref(), Some("Holder"));
    assert_eq!(member.subsets, ["all"]);
    assert!(member.redefines.is_empty());
}

#[test]
fn a_part_under_another_name_is_written_even_when_nothing_else_differs() {
    #[derive(Debug, Clone, Default, PartialEq)]
    struct Named(String);
    impl SysmlStruct for Named {
        const TYPE: &'static str = "Named";
        fn declare_features(_: &mut Body) {}
        fn write_features(&self, _: &Self, _: &mut Body) {}
        fn read_features(&mut self, _: &Feature, _: &mut Reader) {}
        fn usage_name(&self) -> Option<&str> {
            Some(&self.0)
        }
    }
    sysml_dsl::ir::sysml_struct_value!(Named);
    let d = of_kind("cpu", FeatureKind::Part);
    let name = |n: &str| {
        let v = Named(n.into());
        let out = written(&v, Some(&v), &d);
        out.parts
            .first()
            .map(|p| p.name.clone().unwrap_or_default())
    };
    assert_eq!(name("cpu"), None);
    assert_eq!(name("brain"), Some("brain".into()));
}

#[test]
fn members_of_a_list_are_the_parts_of_its_type_that_belong_to_no_other_field() {
    let mut from = Feature::default();
    for name in [
        "own",
        "other",
        "pair",
        "port",
        "by_subset",
        "elsewhere",
        "renamed",
    ] {
        let kid = from.entry(name);
        kid.is_part = name != "port";
        kid.is_port = name == "port";
        kid.is_collection = name == "pair";
        kid.ty = Some("Holder".into());
    }
    let kid = |f: &mut Feature, name: &str, subset: &str| {
        let k = f.entry(name);
        k.subsets = vec![subset.into()];
        k.ty = None;
    };
    kid(&mut from, "by_subset", "list");
    kid(&mut from, "elsewhere", "others");
    from.entry("renamed").renames = Some("other".into());
    let is_a = |a: &str, b: &str| a == b;
    let mut r = Reader::new(&is_a, "x");
    let d = of_kind("list", FeatureKind::Part);
    let found = Holder::read_list(&from, &d, &["other"], &mut r).unwrap();
    let names: Vec<&str> = found.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["own", "by_subset"]);
    // A list of attributes takes neither parts nor ports.
    let d = of_kind("rest", FeatureKind::Attribute);
    from.entry("plain").ty = Some("Holder".into());
    let found = Holder::read_list(&from, &d, &["other"], &mut r).unwrap();
    let names: Vec<&str> = found.iter().map(|h| h.name.as_str()).collect();
    assert_eq!(names, ["plain"]);
}

/// `part cpu : Cpu` beside an optional field of that type: one is taken, two are reported.
#[test]
fn an_optional_part_under_a_name_of_the_models_own() {
    let d = of_kind("h", FeatureKind::Part);
    let mut from = Feature::default();
    let part = |f: &mut Feature, name: &str| {
        let k = f.entry(name);
        (k.is_part, k.ty) = (true, Some("Holder".into()));
    };
    from.entry("h").optional = true;
    part(&mut from, "mine");
    let name = |from: &Feature| {
        let (v, warnings) = read(None::<Holder>, from, &d);
        (v.map(|h| h.name), warnings.len())
    };
    assert_eq!(name(&from), (Some("mine".into()), 0));
    part(&mut from, "second");
    assert_eq!(name(&from), (Some("mine".into()), 1));
}

#[test]
fn a_reference_is_written_as_a_bound_ref() {
    let d = of_kind("main", FeatureKind::Reference);
    let value = |paths: &[&str]| {
        let v: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let mut out = Body::default();
        reference::write(&v, &vec!["before".into()], &d, &mut out);
        let p = &out.parts[0];
        assert!(p.is_ref && p.is_bare_ref && p.value_is_bound);
        assert_eq!(p.redefines, ["main"]);
        p.default_value.as_ref().unwrap().as_str().to_string()
    };
    assert_eq!(value(&[]), "null");
    assert_eq!(value(&["ecu.clock"]), "ecu.clock");
    assert_eq!(value(&["a", "b"]), "(a, b)");
}

// ---------------------------------------------------------------------------------------------
// Limits and Rust source
// ---------------------------------------------------------------------------------------------

#[test]
fn limits_hold_for_optional_and_listed_numbers() {
    let mut seen = Vec::new();
    let mut one = Some(9);
    one.limit(|x| *x > 7, 7, |x: &i32| seen.push(*x));
    let mut none = None;
    none.limit(|x| *x > 7, 7, |x: &i32| seen.push(*x));
    let mut list = vec![1, 8, 7, 10];
    list.limit(|x| *x > 7, 7, |x: &i32| seen.push(*x));
    assert_eq!((one, none, list), (Some(7), None, vec![1, 7, 7, 7]));
    assert_eq!(seen, [9, 8, 10]);
}

#[test]
fn rust_source_of_every_kind_of_value() {
    let ip = |t: &str| t.parse::<IpAddr>().unwrap().rust();
    assert_eq!(true.rust(), "true");
    assert_eq!(
        ip("10.0.0.7"),
        "std::net::IpAddr::V4(std::net::Ipv4Addr::new(10, 0, 0, 7))"
    );
    assert_eq!(
        ip("fe80::1"),
        "std::net::IpAddr::V6(std::net::Ipv6Addr::new(0xfe80, 0x0, 0x0, 0x0, 0x0, 0x0, 0x0, 0x1))"
    );
    assert_eq!(
        Quantity::new(2.0, "km").rust(),
        "Quantity::new(2.0, \"km\")"
    );
    assert_eq!([1u8, 2].rust(), "[1, 2]");
    assert_eq!((1u8, "a".to_string()).rust(), "(1, \"a\".into())");
    assert_eq!(vec![1u8, 2].rust(), "vec![1, 2]");
    let map = BTreeMap::from([(1u8, true), (2, false)]);
    assert_eq!(map.rust(), "[\n    (1, true),\n    (2, false),\n]\n.into()");
    assert_eq!(BTreeMap::<u8, u8>::new().rust(), "Default::default()");
    assert_eq!(
        vec![map, BTreeMap::new()].rust(),
        "vec![\n    [\n        (1, true),\n        (2, false),\n    ]\n    .into(),\n    Default::default(),\n]"
    );
}
