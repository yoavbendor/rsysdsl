//! Closed SI unit table and `const fn` dimensional analysis (`#![no_std]`, zero-alloc).
//!
//! Every unit symbol accepted by `#[sysml::attr(unit = "...")]` is either an *atom* from
//! [`UNITS`] or a product/quotient of atoms built with `*`, `/`, `^<int>` and parentheses
//! (e.g. `"N*m"`, `"m^3/s"`, `"W/(m^2*K)"`, `"1/h"`). Each atom maps to its base-dimension
//! exponents over the seven SI base quantities `[L, M, T, I, Θ, N, J]`
//! (length, mass, time, electric current, thermodynamic temperature, amount of substance,
//! luminous intensity) and information. Dimensionless units (`"1"`, `"%"`, `"dB"`, `"rad"`, ...)
//! have all-zero exponents. Next to the dimension an atom has its size in SI units ([`Unit`]):
//! this is the one place of the project that knows that a gram is 0.001 kg.
//!
//! The same table is used by `sysml-macros` at expansion time (unknown unit symbols and
//! dimensionally inconsistent `#[sysml::require_constraint]` expressions are compile errors) and
//! by generated `const` assertions for `#[sysml::transition(guard = ...)]`, whose operand units
//! live on other `#[sysml::item]` / `#[sysml::part]` types.

/// How many base dimensions there are.
const BASES: usize = 8;

/// Base-dimension exponents `[L, M, T, I, Θ, N, J, bit]`. Information is no dimension in the SI;
/// it is one here, so that a size is not taken for a count or a data rate for a frequency.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dim(pub [i8; BASES]);

impl Dim {
    pub const ONE: Dim = Dim([0; BASES]);

    pub const fn mul(self, o: Dim) -> Dim {
        let mut out = [0i8; BASES];
        let mut i = 0;
        while i < BASES {
            out[i] = self.0[i] + o.0[i];
            i += 1;
        }
        Dim(out)
    }

    pub const fn div(self, o: Dim) -> Dim {
        self.mul(o.powi(-1))
    }

    pub const fn powi(self, p: i8) -> Dim {
        let mut out = [0i8; BASES];
        let mut i = 0;
        while i < BASES {
            out[i] = self.0[i] * p;
            i += 1;
        }
        Dim(out)
    }

    pub const fn eq(self, o: Dim) -> bool {
        let mut i = 0;
        while i < BASES {
            if self.0[i] != o.0[i] {
                return false;
            }
            i += 1;
        }
        true
    }

    const fn is_dimensionless(self) -> bool {
        self.eq(Dim::ONE)
    }
}

/// What a unit symbol means: its dimension and its size in the SI unit of that dimension.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unit {
    pub dim: Dim,
    /// `0.001` for `g`. `None` when no factor converts it: `°C` has another zero, `dB` is a logarithm.
    pub scale: Option<f64>,
}

impl Unit {
    pub const fn mul(self, o: Unit) -> Unit {
        let scale = match (self.scale, o.scale) {
            (Some(a), Some(b)) => Some(a * b),
            _ => None,
        };
        Unit {
            dim: self.dim.mul(o.dim),
            scale,
        }
    }

    pub const fn div(self, o: Unit) -> Unit {
        let scale = match (self.scale, o.scale) {
            (Some(a), Some(b)) => Some(a / b),
            _ => None,
        };
        Unit {
            dim: self.dim.div(o.dim),
            scale,
        }
    }

    pub const fn powi(self, p: i8) -> Unit {
        let one = Unit {
            dim: Dim::ONE,
            scale: Some(1.0),
        };
        let mut out = one;
        let mut i = 0;
        while i < p.unsigned_abs() {
            out = if p < 0 { out.div(self) } else { out.mul(self) };
            i += 1;
        }
        out
    }

    /// Whether numbers in the two units mean the same: `J/s` and `W`, not `g` and `kg`.
    pub const fn same_scale(self, o: Unit) -> bool {
        match (self.scale, o.scale) {
            (Some(a), Some(b)) => (a - b).abs() <= 1e-9 * a.abs(),
            _ => false,
        }
    }
}

const fn d(l: i8, m: i8, t: i8, i: i8, th: i8, n: i8, j: i8) -> Dim {
    Dim([l, m, t, i, th, n, j, 0])
}

/// One entry of the closed unit table.
#[derive(Debug, Clone, Copy)]
pub struct UnitDef {
    pub symbol: &'static str,
    pub unit: Unit,
    pub name: &'static str,
    /// `""` when the symbol resolves in the OMG `SI` standard library (accepted by
    /// `#[sysml::attr(unit = ...)]`); otherwise the accepted OMG spelling to use instead.
    pub use_instead: &'static str,
}

impl UnitDef {
    /// `true` if the symbol resolves in the OMG standard library (`private import SI::*;`).
    pub const fn is_omg(&self) -> bool {
        self.use_instead.is_empty()
    }
}

const fn u(symbol: &'static str, dim: Dim, scale: f64, name: &'static str) -> UnitDef {
    x(symbol, dim, scale, name, "")
}

/// A symbol that is dimensionally understood but NOT defined in the OMG standard library
/// (emitting it would fail `rsysdsl audit --stdlib --strict` with an unresolved reference).
const fn x(
    symbol: &'static str,
    dim: Dim,
    scale: f64,
    name: &'static str,
    use_instead: &'static str,
) -> UnitDef {
    let scale = if scale == NO_FACTOR {
        None
    } else {
        Some(scale)
    };
    UnitDef {
        symbol,
        unit: Unit { dim, scale },
        name,
        use_instead,
    }
}

/// The scale of a unit that no factor converts, in the table below. A turn is one period of a
/// frequency (Hz) and 2π of an angle (rad/s): `rpm` has no factor that is right for both.
const NO_FACTOR: f64 = 0.0;

const ONE: Dim = Dim::ONE;
const LEN: Dim = d(1, 0, 0, 0, 0, 0, 0);
const MASS: Dim = d(0, 1, 0, 0, 0, 0, 0);
const TIME: Dim = d(0, 0, 1, 0, 0, 0, 0);
const CURR: Dim = d(0, 0, 0, 1, 0, 0, 0);
const TEMP: Dim = d(0, 0, 0, 0, 1, 0, 0);
const AMT: Dim = d(0, 0, 0, 0, 0, 1, 0);
const LUM: Dim = d(0, 0, 0, 0, 0, 0, 1);
const AREA: Dim = d(2, 0, 0, 0, 0, 0, 0);
const VOL: Dim = d(3, 0, 0, 0, 0, 0, 0);
const FREQ: Dim = d(0, 0, -1, 0, 0, 0, 0);
const FORCE: Dim = d(1, 1, -2, 0, 0, 0, 0);
const PRESS: Dim = d(-1, 1, -2, 0, 0, 0, 0);
const ENERGY: Dim = d(2, 1, -2, 0, 0, 0, 0);
const POWER: Dim = d(2, 1, -3, 0, 0, 0, 0);
const CHARGE: Dim = d(0, 0, 1, 1, 0, 0, 0);
const VOLT: Dim = d(2, 1, -3, -1, 0, 0, 0);
const OHM: Dim = d(2, 1, -3, -2, 0, 0, 0);
const SIEMENS: Dim = d(-2, -1, 3, 2, 0, 0, 0);
const FARAD: Dim = d(-2, -1, 4, 2, 0, 0, 0);
const HENRY: Dim = d(2, 1, -2, -2, 0, 0, 0);
const WEBER: Dim = d(2, 1, -2, -1, 0, 0, 0);
const TESLA: Dim = d(0, 1, -2, -1, 0, 0, 0);
const INFO: Dim = Dim([0, 0, 0, 0, 0, 0, 0, 1]);
const LUX: Dim = d(-2, 0, 0, 0, 0, 0, 1);

const DEGREE: f64 = core::f64::consts::PI / 180.0;

/// The closed table of atomic unit symbols (SI base, SI derived, prefixed forms and a few
/// accepted non-SI units). Composite units are formed from these with `*`, `/`, `^`, `( )`.
///
/// Entries built with `u(...)` resolve in the OMG `SI` library and are accepted by
/// `#[sysml::attr(unit = ...)]`; entries built with `x(...)` are known (so dimension checks and
/// diagnostics understand them) but rejected with their `use_instead` spelling, because the OMG
/// library does not define them (e.g. `kN`, `ms`, `%`).
pub const UNITS: &[UnitDef] = &[
    // Dimensionless
    u("1", ONE, 1.0, "one"),
    x(
        "%",
        ONE,
        1e-2,
        "percent",
        "1 (omit `unit`; store a 0..1 fraction or name the field `*_pct`)",
    ),
    x(
        "ppm",
        ONE,
        1e-6,
        "parts per million",
        "1 (omit `unit` and document the scale)",
    ),
    u("dB", ONE, NO_FACTOR, "decibel"),
    u("rad", ONE, 1.0, "radian"),
    x("deg", ONE, DEGREE, "degree (angle)", "°"),
    u("°", ONE, DEGREE, "degree (angle)"),
    u("sr", ONE, 1.0, "steradian"),
    // Length
    u("m", LEN, 1.0, "metre"),
    u("km", LEN, 1e3, "kilometre"),
    u("cm", LEN, 1e-2, "centimetre"),
    u("mm", LEN, 1e-3, "millimetre"),
    x("μm", LEN, 1e-6, "micrometre", "m"),
    x("um", LEN, 1e-6, "micrometre", "m"),
    u("nm", LEN, 1e-9, "nanometre"),
    x("au", LEN, 149_597_870_700.0, "astronomical unit", "m"),
    // Area / volume
    x("ha", AREA, 1e4, "hectare", "m^2"),
    u("L", VOL, 1e-3, "litre"),
    x("l", VOL, 1e-3, "litre", "L"),
    u("mL", VOL, 1e-6, "millilitre"),
    // Mass
    u("kg", MASS, 1.0, "kilogram"),
    u("g", MASS, 1e-3, "gram"),
    x("mg", MASS, 1e-6, "milligram", "g"),
    x("t", MASS, 1e3, "tonne", "kg"),
    // Time
    u("s", TIME, 1.0, "second"),
    x("ms", TIME, 1e-3, "millisecond", "s"),
    x("μs", TIME, 1e-6, "microsecond", "s"),
    x("µs", TIME, 1e-6, "microsecond", "s"),
    x("us", TIME, 1e-6, "microsecond", "s"),
    x("ns", TIME, 1e-9, "nanosecond", "s"),
    u("min", TIME, 60.0, "minute"),
    u("h", TIME, 3600.0, "hour"),
    u("d", TIME, 86_400.0, "day"),
    // Electric current
    u("A", CURR, 1.0, "ampere"),
    x("mA", CURR, 1e-3, "milliampere", "A"),
    x("kA", CURR, 1e3, "kiloampere", "A"),
    // Temperature
    u("K", TEMP, 1.0, "kelvin"),
    u("°C", TEMP, NO_FACTOR, "degree Celsius"),
    x("degC", TEMP, NO_FACTOR, "degree Celsius", "°C"),
    // Amount of substance / luminous intensity
    u("mol", AMT, 1.0, "mole"),
    u("cd", LUM, 1.0, "candela"),
    u("lm", LUM, 1.0, "lumen"),
    u("lx", LUX, 1.0, "lux"),
    // Frequency / rotation rate
    u("Hz", FREQ, 1.0, "hertz"),
    x("kHz", FREQ, 1e3, "kilohertz", "Hz"),
    x("MHz", FREQ, 1e6, "megahertz", "Hz"),
    x("GHz", FREQ, 1e9, "gigahertz", "Hz"),
    x("rpm", FREQ, NO_FACTOR, "revolutions per minute", "1/min"),
    // Information
    u("bit", INFO, 1.0, "bit"),
    x("kbit", INFO, 1e3, "kilobit", "bit"),
    x("Mbit", INFO, 1e6, "megabit", "bit"),
    x("Gbit", INFO, 1e9, "gigabit", "bit"),
    u("B", INFO, 8.0, "byte"),
    x("byte", INFO, 8.0, "byte", "B"),
    x("kB", INFO, 8e3, "kilobyte", "B"),
    x("KiB", INFO, 8.0 * 1024.0, "kibibyte", "B"),
    x("MB", INFO, 8e6, "megabyte", "B"),
    x("MiB", INFO, 8.0 * 1_048_576.0, "mebibyte", "B"),
    // Force / pressure
    u("N", FORCE, 1.0, "newton"),
    x("kN", FORCE, 1e3, "kilonewton", "N"),
    x("MN", FORCE, 1e6, "meganewton", "N"),
    u("Pa", PRESS, 1.0, "pascal"),
    x("kPa", PRESS, 1e3, "kilopascal", "Pa"),
    x("MPa", PRESS, 1e6, "megapascal", "Pa"),
    x("bar", PRESS, 1e5, "bar", "Pa"),
    // Energy / power
    u("J", ENERGY, 1.0, "joule"),
    u("kJ", ENERGY, 1e3, "kilojoule"),
    u("MJ", ENERGY, 1e6, "megajoule"),
    x("Wh", ENERGY, 3600.0, "watt hour", "J"),
    x("kWh", ENERGY, 3.6e6, "kilowatt hour", "J"),
    u("eV", ENERGY, 1.602_176_634e-19, "electronvolt"),
    u("W", POWER, 1.0, "watt"),
    x("mW", POWER, 1e-3, "milliwatt", "W"),
    u("kW", POWER, 1e3, "kilowatt"),
    x("MW", POWER, 1e6, "megawatt", "W"),
    // Electromagnetism
    u("C", CHARGE, 1.0, "coulomb"),
    x("Ah", CHARGE, 3600.0, "ampere hour", "C"),
    x("mAh", CHARGE, 3.6, "milliampere hour", "C"),
    u("V", VOLT, 1.0, "volt"),
    x("mV", VOLT, 1e-3, "millivolt", "V"),
    x("kV", VOLT, 1e3, "kilovolt", "V"),
    u("Ω", OHM, 1.0, "ohm"),
    x("ohm", OHM, 1.0, "ohm", "Ω"),
    u("S", SIEMENS, 1.0, "siemens"),
    u("F", FARAD, 1.0, "farad"),
    u("H", HENRY, 1.0, "henry"),
    u("Wb", WEBER, 1.0, "weber"),
    u("T", TESLA, 1.0, "tesla"),
];

/// Size of a unit of the table in SI units, for the constants below.
const fn si(unit: &str) -> f64 {
    match parse_unit(unit) {
        Some(Unit { scale: Some(s), .. }) => s,
        _ => panic!("no factor converts this unit"),
    }
}

macro_rules! conversions {
    ($($name:ident = $factor:expr => $si:literal,)*) => {
        /// Factors that convert a value to SI units: `default = 37.0 * WH, unit = "J"` in a model
        /// (checked against the unit), and `37.0 * WH` in any Rust code.
        pub mod factors {
            use super::si;
            $(pub const $name: f64 = $factor;)*
        }
        /// The same for the macros: name, factor, and the SI unit of the result.
        pub const CONVERSIONS: &[(&str, f64, &str)] =
            &[$((stringify!($name), factors::$name, $si)),*];
    };
}

conversions! {
    MM = si("mm") => "m",
    CM = si("cm") => "m",
    KM = si("km") => "m",
    IN = 0.0254 => "m",
    FT = 0.3048 => "m",
    NM = 1852.0 => "m",
    KNOT = 1852.0 / 3600.0 => "m/s",
    KM_H = si("km/h") => "m/s",
    G = si("g") => "kg",
    TONNE = si("t") => "kg",
    LB = 0.45359237 => "kg",
    KN = si("kN") => "N",
    LBF = 4.4482216152605 => "N",
    KW = si("kW") => "W",
    MW = si("MW") => "W",
    PS = 735.49875 => "W",
    BHP = 745.6998715822702 => "W",
    HP = 745.6998715822702 => "W",
    KJ = si("kJ") => "J",
    MJ = si("MJ") => "J",
    WH = si("Wh") => "J",
    KWH = si("kWh") => "J",
    KPA = si("kPa") => "Pa",
    MPA = si("MPa") => "Pa",
    BAR = si("bar") => "Pa",
    PSI = 6894.757293168361 => "Pa",
    ATM = 101_325.0 => "Pa",
    MS = si("ms") => "s",
    MIN = si("min") => "s",
    HOUR = si("h") => "s",
    DAY = si("d") => "s",
    DEG = si("°") => "rad",
    KHZ = si("kHz") => "Hz",
    MHZ = si("MHz") => "Hz",
    GHZ = si("GHz") => "Hz",
}

/// Common composite spellings offered as "did you mean" suggestions (all parse via [`parse_unit`]).
pub const COMMON_COMPOSITES: &[&str] = &[
    "m/s", "m/s^2", "rad/s", "rad/s^2", "kg/s", "m^2", "m^3", "m^3/s", "kg/m^3", "N*m", "W/K",
    "W/m^2", "J/K", "J/kg", "J/(kg*K)", "W/(m*K)", "1/s", "1/h", "km/h", "L/min", "V/m", "A/m",
];

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Look up an atomic unit symbol in the closed [`UNITS`] table.
const fn lookup_atom(sym: &[u8]) -> Option<&'static UnitDef> {
    let mut i = 0;
    while i < UNITS.len() {
        if bytes_eq(UNITS[i].symbol.as_bytes(), sym) {
            return Some(&UNITS[i]);
        }
        i += 1;
    }
    None
}

const fn is_delim(b: u8) -> bool {
    matches!(b, b'*' | b'/' | b'^' | b'(' | b')' | b' ')
}

const fn skip_ws(s: &[u8], mut i: usize) -> usize {
    while i < s.len() && s[i] == b' ' {
        i += 1;
    }
    i
}

/// Parse result: `Ok((unit, next_index))` or `Err(())`.
type PRes = Result<(Unit, usize), ()>;

const fn parse_product(s: &[u8], i: usize) -> PRes {
    let (mut acc, mut i) = match parse_factor(s, i) {
        Ok(v) => v,
        Err(()) => return Err(()),
    };
    loop {
        i = skip_ws(s, i);
        if i >= s.len() || (s[i] != b'*' && s[i] != b'/') {
            return Ok((acc, i));
        }
        let is_div = s[i] == b'/';
        let (rhs, next) = match parse_factor(s, i + 1) {
            Ok(v) => v,
            Err(()) => return Err(()),
        };
        acc = if is_div { acc.div(rhs) } else { acc.mul(rhs) };
        i = next;
    }
}

const fn parse_factor(s: &[u8], i: usize) -> PRes {
    let mut i = skip_ws(s, i);
    if i >= s.len() {
        return Err(());
    }
    let base = if s[i] == b'(' {
        let (inner, next) = match parse_product(s, i + 1) {
            Ok(v) => v,
            Err(()) => return Err(()),
        };
        let next = skip_ws(s, next);
        if next >= s.len() || s[next] != b')' {
            return Err(());
        }
        i = next + 1;
        inner
    } else {
        let start = i;
        while i < s.len() && !is_delim(s[i]) {
            i += 1;
        }
        if i == start {
            return Err(());
        }
        let (_, tail) = s.split_at(start);
        let (atom, _) = tail.split_at(i - start);
        match lookup_atom(atom) {
            Some(def) => def.unit,
            None => return Err(()),
        }
    };
    let j = skip_ws(s, i);
    if j < s.len() && s[j] == b'^' {
        let mut k = skip_ws(s, j + 1);
        let neg = k < s.len() && s[k] == b'-';
        if neg {
            k += 1;
        }
        let start = k;
        let mut p: i32 = 0;
        while k < s.len() && s[k].is_ascii_digit() {
            p = p * 10 + (s[k] - b'0') as i32;
            if p > 16 {
                return Err(());
            }
            k += 1;
        }
        if k == start {
            return Err(());
        }
        let p = if neg { -(p as i8) } else { p as i8 };
        return Ok((base.powi(p), k));
    }
    Ok((base, i))
}

/// Parse a unit symbol (atom or composite). `None` = unknown unit.
pub const fn parse_unit(unit: &str) -> Option<Unit> {
    let s = unit.as_bytes();
    match parse_product(s, 0) {
        Ok((unit, i)) => {
            if skip_ws(s, i) == s.len() {
                Some(unit)
            } else {
                None
            }
        }
        Err(()) => None,
    }
}

/// `value` in `from`, as a number in `to`. `None` when no factor leads from one to the other.
pub const fn convert(value: f64, from: &str, to: &str) -> Option<f64> {
    if bytes_eq(from.as_bytes(), to.as_bytes()) {
        return Some(value);
    }
    let (Some(f), Some(t)) = (parse_unit(from), parse_unit(to)) else {
        return None;
    };
    match (f.scale, t.scale) {
        (Some(_), Some(_)) if !f.dim.eq(t.dim) => None,
        (Some(a), Some(b)) => Some(rescale(value, a, b)),
        _ => None,
    }
}

/// `value` of a unit of `from` base units in one of `to`. Most factors are whole numbers one way or
/// the other, and with those the result is rounded once: 300 g are `300 / 1000` kg.
pub const fn rescale(value: f64, from: f64, to: f64) -> f64 {
    match (whole(from / to), whole(to / from)) {
        (Some(factor), _) => value * factor,
        (_, Some(factor)) => value / factor,
        _ => value * from / to,
    }
}

/// `x` if it is a whole number, but for the rounding of a division.
const fn whole(x: f64) -> Option<f64> {
    let nearest = (x + 0.5) as u64 as f64;
    if (x - nearest).abs() <= 1e-12 * x {
        Some(nearest)
    } else {
        None
    }
}

/// Outcome of checking a unit symbol for use in `#[sysml::attr(unit = ...)]`.
#[derive(Debug, Clone, Copy)]
pub enum UnitCheck {
    /// Well-formed and every atom resolves in the OMG standard library.
    Ok(Dim),
    /// Not a well-formed product/quotient of known atoms.
    Unknown,
    /// A bare `"1"`: dimensionless quantities carry no unit in SysML v2.
    BareOne,
    /// Well-formed but uses an atom absent from the OMG library.
    NotInOmg(&'static UnitDef),
}

/// Check a unit symbol against the closed table *and* OMG standard-library resolvability.
pub const fn check_unit(unit: &str) -> UnitCheck {
    let dim = match parse_unit(unit) {
        Some(u) => u.dim,
        None => return UnitCheck::Unknown,
    };
    let s = unit.as_bytes();
    let mut i = 0;
    let mut only_one = true;
    while i < s.len() {
        let c = s[i];
        if c == b'^' {
            i = skip_ws(s, i + 1);
            if i < s.len() && s[i] == b'-' {
                i += 1;
            }
            while i < s.len() && s[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }
        if is_delim(c) {
            i += 1;
            continue;
        }
        let start = i;
        while i < s.len() && !is_delim(s[i]) {
            i += 1;
        }
        let (_, tail) = s.split_at(start);
        let (atom, _) = tail.split_at(i - start);
        if !bytes_eq(atom, b"1") {
            only_one = false;
        }
        if let Some(def) = lookup_atom(atom) {
            if !def.is_omg() {
                return UnitCheck::NotInOmg(def);
            }
        }
    }
    if only_one {
        return UnitCheck::BareOne;
    }
    UnitCheck::Ok(dim)
}

/// Returns `true` if `unit` is a known atom or a well-formed composite of known atoms.
pub const fn is_known_unit(unit: &str) -> bool {
    parse_unit(unit).is_some()
}

// ---------------------------------------------------------------------------------------------
// Dimension values for expression checking
// ---------------------------------------------------------------------------------------------

/// Kind of a [`DimVal`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DimKind {
    /// Operand has no (or an unparseable) unit: dimension checks involving it are skipped.
    Unknown,
    /// Numeric literal: compatible with any dimension (`x <= 100.0`, `2.0 * x`).
    Wildcard,
    /// Operand has a known dimension.
    Known,
}

/// Unit of one (sub)expression, with its symbol where it is that of a field.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DimVal<'a> {
    pub kind: DimKind,
    pub unit: Unit,
    /// Unit symbol as written on the field (empty for a product, a quotient and a literal).
    pub label: &'a str,
}

const NO_UNIT: Unit = Unit {
    dim: Dim::ONE,
    scale: Some(1.0),
};

impl<'a> DimVal<'a> {
    pub const UNKNOWN: Self = DimVal {
        kind: DimKind::Unknown,
        unit: NO_UNIT,
        label: "",
    };
    pub const WILDCARD: Self = DimVal {
        kind: DimKind::Wildcard,
        unit: NO_UNIT,
        label: "",
    };

    /// Unit of a field whose `#[sysml::attr(unit = ...)]` is `unit` (`""` = no unit).
    pub const fn from_unit(label: &'a str) -> DimVal<'a> {
        match parse_unit(label) {
            Some(unit) => DimVal {
                kind: DimKind::Known,
                unit,
                label,
            },
            None => DimVal::UNKNOWN,
        }
    }

    pub const fn known(unit: Unit) -> Self {
        DimVal {
            kind: DimKind::Known,
            unit,
            label: "",
        }
    }

    /// `a * b`
    pub const fn mul(self, o: Self) -> Self {
        match (self.kind, o.kind) {
            (DimKind::Unknown, _) | (_, DimKind::Unknown) => DimVal::UNKNOWN,
            (DimKind::Wildcard, _) => o,
            (_, DimKind::Wildcard) => self,
            (DimKind::Known, DimKind::Known) => DimVal::known(self.unit.mul(o.unit)),
        }
    }

    /// `a / b`
    pub const fn div(self, o: Self) -> Self {
        match (self.kind, o.kind) {
            (DimKind::Unknown, _) | (_, DimKind::Unknown) => DimVal::UNKNOWN,
            (_, DimKind::Wildcard) => self,
            _ => DimVal::known(self.unit.div(o.unit)),
        }
    }

    /// `a + b`, `a - b`, `if c { a } else { b }` (assumes that both are in one unit). A side whose
    /// unit is not known has to be in that of the other one.
    pub const fn add(self, o: Self) -> Self {
        let (left, o) = (self.beside(o), o.beside(self));
        left.sum(o)
    }

    const fn sum(self, o: Self) -> Self {
        match (self.kind, o.kind) {
            (DimKind::Known, _) => self,
            (_, DimKind::Known) | (DimKind::Wildcard, _) => o,
            _ => self,
        }
    }

    /// A literal beside `o`: it is in the unit of `o` (`mass <= 5.0`), but beside a ratio of two
    /// values a number and nothing else (`load / limit <= 0.5`, also for grams and kilograms).
    const fn beside(self, o: Self) -> Self {
        let is_ratio = matches!(o.kind, DimKind::Known) && o.label.is_empty();
        match self.kind {
            DimKind::Wildcard if is_ratio && o.unit.dim.is_dimensionless() => {
                DimVal::known(NO_UNIT)
            }
            _ => self,
        }
    }

    /// `true` unless both sides have a known dimension and the dimensions differ.
    pub const fn compatible(self, o: Self) -> bool {
        !self.both_known(o) || self.unit.dim.eq(o.unit.dim)
    }

    /// `true` unless the numbers of both sides are known to be in different units of one dimension.
    pub const fn same_scale(self, o: Self) -> bool {
        !self.beside(o).both_known(o.beside(self))
            || !self.label.is_empty() && bytes_eq(self.label.as_bytes(), o.label.as_bytes())
            || self.unit.same_scale(o.unit)
            // `t1 - t2` of two temperatures in °C: a difference, which has no zero to disagree on.
            || (self.unit.scale.is_none() || o.unit.scale.is_none())
                && (self.label.is_empty() || o.label.is_empty())
    }

    const fn both_known(self, o: Self) -> bool {
        matches!((self.kind, o.kind), (DimKind::Known, DimKind::Known))
    }
}

// ---------------------------------------------------------------------------------------------
// Fixed-capacity message buffer (const-evaluable diagnostics)
// ---------------------------------------------------------------------------------------------

/// Fixed-capacity UTF-8 message buffer usable in `const` evaluation.
#[derive(Clone, Copy)]
pub struct MsgBuf {
    buf: [u8; 512],
    len: usize,
}

impl MsgBuf {
    pub const fn new() -> Self {
        MsgBuf {
            buf: [0; 512],
            len: 0,
        }
    }

    pub const fn push(mut self, s: &str) -> Self {
        let b = s.as_bytes();
        // Never split a multi-byte char: only append whole strings that fit.
        if self.len + b.len() > self.buf.len() {
            return self;
        }
        let mut i = 0;
        while i < b.len() {
            self.buf[self.len] = b[i];
            self.len += 1;
            i += 1;
        }
        self
    }

    const fn push_i8(self, v: i8) -> Self {
        const DIGITS: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
        let mut s = self;
        let mut n = v as i32;
        if n < 0 {
            s = s.push("-");
            n = -n;
        }
        if n >= 10 {
            s = s.push(DIGITS[(n / 10) as usize]);
        }
        s.push(DIGITS[(n % 10) as usize])
    }

    /// Append a dimension in base-SI form, e.g. `kg*m^2*s^-3`, `K`, or `1`.
    /// `x` is in [kg]
    pub const fn push_unit(self, src: &str, v: DimVal) -> Self {
        let m = self.push("`").push(src).push("` is in ");
        if v.label.is_empty() {
            m.push("another multiple of ").push_dim(v.unit.dim)
        } else {
            m.push("[").push(v.label).push("]")
        }
    }

    pub const fn push_dim(self, dim: Dim) -> Self {
        // Conventional order: kg first (indices into the exponents of `Dim`)
        const ORDER: [usize; BASES] = [1, 0, 2, 3, 4, 5, 6, 7];
        const SYM: [&str; BASES] = ["m", "kg", "s", "A", "K", "mol", "cd", "bit"];
        let mut s = self;
        let mut first = true;
        let mut k = 0;
        while k < BASES {
            let idx = ORDER[k];
            let e = dim.0[idx];
            if e != 0 {
                if !first {
                    s = s.push("*");
                }
                first = false;
                s = s.push(SYM[idx]);
                if e != 1 {
                    s = s.push("^");
                    s = s.push_i8(e);
                }
            }
            k += 1;
        }
        if first {
            s = s.push("1");
        }
        s
    }

    pub const fn as_str(&self) -> &str {
        let (head, _) = self.buf.split_at(self.len);
        match core::str::from_utf8(head) {
            Ok(s) => s,
            Err(_) => "dimension mismatch",
        }
    }
}

impl Default for MsgBuf {
    fn default() -> Self {
        Self::new()
    }
}

const fn push_side(m: MsgBuf, src: &str, v: DimVal) -> MsgBuf {
    let mut m = m.push("`").push(src).push("`");
    if !v.label.is_empty() {
        m = m.push(" [").push(v.label).push("]");
    }
    m.push(" has dimension ").push_dim(v.unit.dim)
}

/// Why the two sides cannot be compared or added, or `None` if they can, after a conversion if
/// need be. Used by the macros where they know the units, and by [`crate::one_unit`] elsewhere.
pub const fn unit_mismatch(
    op: &str,
    lsrc: &str,
    l: DimVal,
    rsrc: &str,
    r: DimVal,
) -> Option<MsgBuf> {
    if !l.compatible(r) {
        return Some(dimension_message(op, lsrc, l, rsrc, r));
    }
    if l.same_scale(r) || l.unit.scale.is_some() && r.unit.scale.is_some() {
        return None;
    }
    let m = MsgBuf::new().push("mixed units in `").push(op).push("`: ");
    let m = m.push_unit(lsrc, l).push(", but ").push_unit(rsrc, r);
    Some(m.push(", and no factor converts one to the other\nhelp: declare both in one unit"))
}

const fn dimension_message(op: &str, lsrc: &str, l: DimVal, rsrc: &str, r: DimVal) -> MsgBuf {
    let m = MsgBuf::new()
        .push("dimension mismatch in `")
        .push(op)
        .push("`: ");
    let m = push_side(m, lsrc, l);
    let m = m.push(", but ");
    let m = push_side(m, rsrc, r);
    m.push(" (both sides of comparisons, `+` and `-` must have the same dimension)")
}

/// `const` assertion for one `#[sysml::satisfy(..., bind(req_attr = design))]` entry (C3 / D6).
///
/// `req_unit` / `design_unit` are the checked units (`""` = not checkable: no unit, `tbd_unit`,
/// `custom_unit`; `"1"` = dimensionless). `design_unit == "*"` is a dimensionless amount (a
/// `budget(cost)` total): the requirement side must be dimensionless or not checkable. Rules:
/// both sides checkable and in units that a factor converts, or neither side checkable.
pub const fn assert_bind_units(
    req_src: &str,
    req_unit: &'static str,
    design_src: &str,
    design_unit: &'static str,
) {
    let r = DimVal::from_unit(req_unit);
    if bytes_eq(design_unit.as_bytes(), b"*") {
        if matches!(r.kind, DimKind::Known) && !r.unit.dim.is_dimensionless() {
            let m = MsgBuf::new()
                .push("binding `")
                .push(req_src)
                .push(" = ")
                .push(design_src)
                .push("`: a cost total is a dimensionless amount, but `")
                .push(req_src)
                .push("` has dimension ")
                .push_dim(r.unit.dim);
            panic!("{}", m.as_str());
        }
        return;
    }
    let d = DimVal::from_unit(design_unit);
    let rk = matches!(r.kind, DimKind::Known);
    let dk = matches!(d.kind, DimKind::Known);
    if rk != dk {
        let (side, other) = if rk {
            (design_src, req_src)
        } else {
            (req_src, design_src)
        };
        let m = MsgBuf::new()
            .push("binding `")
            .push(req_src)
            .push(" = ")
            .push(design_src)
            .push("`: cannot check the dimension: `")
            .push(side)
            .push("` declares no checkable unit while `")
            .push(other)
            .push("` does (declare the same unit on both)");
        panic!("{}", m.as_str());
    }
    if !rk {
        return;
    }
    if let Some(m) = unit_mismatch("bind", req_src, r, design_src, d) {
        panic!("{}", m.as_str());
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::string::String;

    fn dim(unit: &str) -> Option<Dim> {
        parse_unit(unit).map(|u| u.dim)
    }

    #[test]
    fn parses_atoms_and_composites() {
        assert_eq!(dim("W"), Some(POWER));
        assert_eq!(dim("kN"), Some(FORCE));
        assert_eq!(dim("N*m"), Some(ENERGY));
        assert_eq!(dim("m^3/s"), Some(d(3, 0, -1, 0, 0, 0, 0)));
        assert_eq!(dim("1/h"), Some(FREQ));
        assert_eq!(dim("kg/s"), Some(d(0, 1, -1, 0, 0, 0, 0)));
        assert_eq!(dim("W/K"), Some(d(2, 1, -3, 0, -1, 0, 0)));
        assert_eq!(dim("W/(m^2*K)"), Some(d(0, 1, -3, 0, -1, 0, 0)));
        assert_eq!(dim("m/s^-2"), Some(d(1, 0, 2, 0, 0, 0, 0)));
        assert_eq!(dim("rad/s"), Some(FREQ));
        assert_eq!(dim("%"), Some(ONE));
        assert_eq!(dim("dB"), Some(ONE));
        assert_eq!(dim("L"), Some(VOL));
        assert_eq!(dim("°C"), Some(TEMP));
    }

    /// The definitions in base units, from the SI brochure (9th edition, table 4).
    #[test]
    fn derived_units_are_what_the_si_says() {
        for (symbol, base) in [
            ("Hz", "1/s"),
            ("N", "kg*m/s^2"),
            ("Pa", "kg/(m*s^2)"),
            ("J", "kg*m^2/s^2"),
            ("W", "kg*m^2/s^3"),
            ("C", "A*s"),
            ("V", "kg*m^2/(s^3*A)"),
            ("F", "A^2*s^4/(kg*m^2)"),
            ("Ω", "kg*m^2/(s^3*A^2)"),
            ("S", "A^2*s^3/(kg*m^2)"),
            ("Wb", "kg*m^2/(s^2*A)"),
            ("T", "kg/(s^2*A)"),
            ("H", "kg*m^2/(s^2*A^2)"),
            ("lx", "cd/m^2"),
            ("L", "m^3"),
            ("ha", "m^2"),
        ] {
            assert_eq!(dim(symbol), dim(base), "{symbol}");
        }
        // Each base unit is a dimension of its own.
        let base = ["m", "kg", "s", "A", "K", "mol", "cd", "bit"];
        for (i, unit) in base.iter().enumerate() {
            let mut exponents = [0; BASES];
            exponents[i] = 1;
            assert_eq!(dim(unit), Some(Dim(exponents)), "{unit}");
            assert!(!dim(unit).unwrap().is_dimensionless());
        }
        assert!(dim("%").unwrap().is_dimensionless());
    }

    #[test]
    fn powers_and_spaces() {
        assert_eq!(dim("m^2"), Some(d(2, 0, 0, 0, 0, 0, 0)));
        assert_eq!(dim("(m^2)^3"), dim("m^6"));
        assert_eq!(dim("m^16"), dim("(m^4)^4"));
        assert_eq!(dim("m^17"), None);
        assert_eq!(dim("m^0"), Some(ONE));
        assert_eq!(convert(1.0, "km^2", "m^2"), Some(1e6));
        assert_eq!(dim(" ( kg * m ) / s ^ 2 "), Some(FORCE));
        assert_eq!(dim("kg m"), None);
        // The same number to the last bit where both names stand for one size.
        assert_eq!(convert(0.97, "us", "μs"), Some(0.97));
        assert_eq!(convert(0.07, "mg", "mg"), Some(0.07));
        assert!(matches!(check_unit("1^-2"), UnitCheck::BareOne));
        assert!(matches!(check_unit("m ^ -12 * s"), UnitCheck::Ok(_)));
        assert!(matches!(check_unit("m^2*kN"), UnitCheck::NotInOmg(def) if def.symbol == "kN"));
    }

    #[test]
    fn named_factors_are_the_table_s() {
        use factors::*;
        for (factor, value) in [
            (MM, 1e-3),
            (G, 1e-3),
            (KN, 1e3),
            (WH, 3600.0),
            (DAY, 86_400.0),
            (BAR, 1e5),
        ] {
            assert_eq!(factor, value);
        }
        for (factor, value) in [
            (KM_H, 1.0 / 3.6),
            (KNOT, 0.514_444_444),
            (DEG, 0.017_453_292_5),
        ] {
            assert!((factor / value - 1.0).abs() < 1e-8, "{factor} {value}");
        }
    }

    #[test]
    fn omg_resolvability() {
        assert!(matches!(check_unit("m^3/s"), UnitCheck::Ok(_)));
        assert!(matches!(check_unit("J/(kg*K)"), UnitCheck::Ok(_)));
        assert!(matches!(check_unit("1/h"), UnitCheck::Ok(_)));
        assert!(matches!(check_unit("m/s^-2"), UnitCheck::Ok(_)));
        assert!(matches!(check_unit("1"), UnitCheck::BareOne));
        assert!(
            matches!(check_unit("kN"), UnitCheck::NotInOmg(d) if d.use_instead.as_bytes() == b"N")
        );
        assert!(matches!(check_unit("kN*m"), UnitCheck::NotInOmg(_)));
        assert!(matches!(check_unit("%"), UnitCheck::NotInOmg(_)));
        assert!(matches!(check_unit("furlongs"), UnitCheck::Unknown));
    }

    #[test]
    fn rejects_unknown() {
        assert!(!is_known_unit("furlongs"));
        assert_eq!(parse_unit(""), None);
        assert_eq!(parse_unit("m/"), None);
        assert_eq!(parse_unit("m^"), None);
        assert_eq!(parse_unit("(m"), None);
        assert_eq!(parse_unit("kgs"), None);
    }

    #[test]
    fn composites_all_parse() {
        for c in COMMON_COMPOSITES {
            assert!(is_known_unit(c), "{c}");
        }
    }

    #[test]
    fn dimval_algebra() {
        let k = DimVal::from_unit("K");
        let w = DimVal::from_unit("W");
        assert!(!k.compatible(w));
        assert!(k.compatible(DimVal::WILDCARD));
        assert!(k.compatible(DimVal::UNKNOWN));
        let wk = w.div(k);
        assert!(wk.mul(k).compatible(w) && wk.mul(k).same_scale(w));
        let per_s = DimVal::WILDCARD.div(DimVal::from_unit("s"));
        assert!(per_s.compatible(DimVal::from_unit("Hz")));
    }

    /// What the tables that this one replaced said.
    #[test]
    fn every_factor_is_right() {
        let si = |u: &str| parse_unit(u).unwrap().scale;
        for (unit, scale) in [
            ("g", 1e-3),
            ("mg", 1e-6),
            ("t", 1e3),
            ("ms", 1e-3),
            ("us", 1e-6),
            ("μs", 1e-6),
            ("µs", 1e-6),
            ("ns", 1e-9),
            ("min", 60.0),
            ("h", 3600.0),
            ("d", 86400.0),
            ("mW", 1e-3),
            ("kW", 1e3),
            ("MW", 1e6),
            ("kJ", 1e3),
            ("MJ", 1e6),
            ("Wh", 3600.0),
            ("kWh", 3.6e6),
            ("km", 1e3),
            ("cm", 1e-2),
            ("mm", 1e-3),
            ("kHz", 1e3),
            ("MHz", 1e6),
            ("GHz", 1e9),
            ("bit/s", 1.0),
            ("kbit/s", 1e3),
            ("Mbit/s", 1e6),
            ("Gbit/s", 1e9),
            ("B/s", 8.0),
            ("byte", 8.0),
            ("kB", 8e3),
            ("KiB", 8192.0),
            ("MB", 8e6),
            ("MiB", 8388608.0),
            ("km/h", 1000.0 / 3600.0),
            ("L/min", 1e-3 / 60.0),
            ("m/s^2", 1.0),
            ("mm^2", 1e-6),
        ] {
            assert!(
                (si(unit).unwrap() / scale - 1.0).abs() < 1e-12,
                "{unit}: {:?}",
                si(unit)
            );
        }
        assert_eq!(si("°C"), None);
        assert_eq!(si("W/°C"), None);
    }

    #[test]
    fn converts_only_with_a_factor() {
        assert_eq!(convert(500.0, "g", "kg"), Some(0.5));
        assert_eq!(convert(1.0, "kWh", "J"), Some(3.6e6));
        assert_eq!(convert(20.0, "°C", "°C"), Some(20.0));
        assert_eq!(convert(20.0, "°C", "K"), None);
        assert_eq!(convert(1.0, "kg", "m"), None);
        assert_eq!(convert(1.0, "bit/s", "Hz"), None);
    }

    #[test]
    fn only_units_without_a_factor_do_not_mix() {
        let mixed = |a, b| {
            unit_mismatch("<=", "a", DimVal::from_unit(a), "b", DimVal::from_unit(b)).is_some()
        };
        assert!(mixed("°C", "K") && mixed("K", "°C") && mixed("dB", "%"));
        assert!(!mixed("g", "kg") && !mixed("ms", "s") && !mixed("eV", "J"));
        assert!(!mixed("W", "J/s") && !mixed("°C", "°C") && !mixed("°", "deg"));
    }

    #[test]
    fn a_rescaled_number_is_the_nearest_one() {
        assert_eq!(rescale(300.0, 1e-3, 1.0), 0.3);
        assert_eq!(rescale(0.3, 1.0, 1e-3), 300.0);
        assert_eq!(rescale(0.1, 7.0, 7.0), 0.1);
        // `9 * 0.001`, `0.7 * 1 / 0.001` and `0.3 * 1e-6 / 1e-9` are not.
        assert_eq!(rescale(9.0, 1e-3, 1.0), 0.009);
        assert_eq!(rescale(0.7, 1.0, 1e-3), 700.0);
        for tenths in 1..100 {
            let us = tenths as f64 / 10.0;
            assert_eq!(convert(us, "us", "ns"), Some(us * 1000.0));
        }
        assert_eq!(convert(3.6, "km/h", "m/s"), Some(1.0));
        assert_eq!(rescale(3.0, 2.0, 3.0), 2.0);
    }

    #[test]
    fn message_text() {
        let of = |unit| DimVal::from_unit(unit);
        let m = unit_mismatch("<=", "temp_k", of("K"), "power_w", of("W")).unwrap();
        assert_eq!(
            m.as_str(),
            "dimension mismatch in `<=`: `temp_k` [K] has dimension K, but `power_w` [W] has dimension kg*m^2*s^-3 (both sides of comparisons, `+` and `-` must have the same dimension)"
        );
    }

    #[test]
    fn a_dimension_is_written_in_base_units() {
        let text = |unit: &str| String::from(MsgBuf::new().push_dim(dim(unit).unwrap()).as_str());
        assert_eq!(text("1"), "1");
        assert_eq!(text("bit/s"), "s^-1*bit");
        assert_eq!(text("V/m"), "kg*m*s^-3*A^-1");
        assert_eq!(text("mol^12/cd^10"), "mol^12*cd^-10");
        // What does not fit is left out whole.
        let long = "x".repeat(511);
        assert_eq!(
            MsgBuf::new()
                .push(&long)
                .push("ab")
                .push("c")
                .as_str()
                .len(),
            512
        );
        assert_eq!(MsgBuf::default().as_str(), "");
        assert_eq!(MsgBuf::new().push_i8(0).as_str(), "0");
    }

    #[test]
    fn numbers_without_a_unit_take_that_of_the_other_side() {
        let (n, m) = (DimVal::WILDCARD, DimVal::from_unit("m"));
        assert_eq!((n.mul(m), m.mul(n), m.div(n)), (m, m, m));
        assert_eq!((n.add(m), m.add(n), m.add(m)), (m, m, m));
        assert_eq!((n.mul(n), n.div(n)), (n, n));
        assert_eq!(n.div(m).unit.dim, dim("1/m").unwrap());
        let none = DimVal::from_unit("");
        assert_eq!(n.div(n).div(m), n.div(m));
        for unknown in [
            none.mul(m),
            m.mul(none),
            none.div(m),
            m.div(none),
            none.add(n),
            n.add(none),
        ] {
            assert_eq!(unknown.kind, DimKind::Unknown);
        }
        assert_eq!((none.add(m), m.add(none)), (m, m));
    }

    #[test]
    fn a_difference_of_temperatures_has_no_zero() {
        let (c, k) = (DimVal::from_unit("°C"), DimVal::from_unit("K"));
        let difference = DimVal::known(c.unit);
        assert!(difference.same_scale(c) && c.same_scale(difference));
        assert!(!c.same_scale(k) && !k.same_scale(c));
        let (km, area) = (
            DimVal::from_unit("km"),
            DimVal::known(parse_unit("m").unwrap()),
        );
        assert!(!km.same_scale(area));
        assert!(!DimVal::known(km.unit).same_scale(area));
        assert_eq!((km.add(area), area.add(km)), (km, area));
        assert!(!parse_unit("ns")
            .unwrap()
            .same_scale(parse_unit("us").unwrap()));
        // `load / limit <= 0.5` for grams and kilograms: the literal is a number, not in g/kg.
        let ratio = DimVal::known(area.unit.div(km.unit));
        assert!(!DimVal::WILDCARD.same_scale(ratio) && DimVal::WILDCARD.same_scale(km));
        assert!(unit_mismatch("+", "a", km, "b * c", area).is_none());
        let said = unit_mismatch(
            "+",
            "a",
            c,
            "b * c",
            DimVal::known(k.unit.mul(area.unit).div(area.unit)),
        );
        assert!(said.is_none());
    }

    #[test]
    fn a_binding_needs_units_that_a_factor_converts() {
        let refused = |required: &'static str, design: &'static str| {
            let said =
                std::panic::catch_unwind(|| assert_bind_units("r", required, "d", design)).err()?;
            said.downcast_ref::<String>().cloned()
        };
        for (required, design) in [
            ("kg", "kg"),
            ("kg", "g"),
            ("", ""),
            ("1", "*"),
            ("", "*"),
            ("1", "1"),
        ] {
            assert_eq!(refused(required, design), None, "{required} = {design}");
        }
        for (required, design, why) in [
            ("kg", "*", "dimensionless amount"),
            ("kg", "", "`d` declares no checkable unit"),
            ("", "kg", "`r` declares no checkable unit"),
            ("kg", "m", "dimension mismatch"),
            ("°C", "K", "no factor converts"),
        ] {
            let said = refused(required, design).expect(why);
            assert!(said.contains(why), "{said}");
        }
    }
}
