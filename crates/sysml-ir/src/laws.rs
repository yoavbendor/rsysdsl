//! Laws: a calc that is the rate of change of a feature (`#[sysml::calc(rate_of = ..)]`), and
//! the integration of one step.

use crate::math;
use crate::{AttributeUsage, Import, MetadataDef, Package, PackageMember};

/// Library package of `@LawMetadata::RateOf { feature = "ThermalMass::temperature"; }`.
pub const LAWS_PACKAGE: &str = "LawMetadata";
pub const RATE_OF_DEF: &str = "RateOf";

pub fn has_laws(packages: &[Package]) -> bool {
    packages.iter().any(|p| {
        p.members.iter().any(|m| match m {
            PackageMember::Package(inner) => has_laws(std::slice::from_ref(inner)),
            PackageMember::CalcDef(c) | PackageMember::CalcUsage(c) => c.rate_of.is_some(),
            _ => false,
        })
    })
}

pub fn laws_package() -> Package {
    let feature = AttributeUsage {
        name: Some("feature".into()),
        type_name: Some("String".into()),
        ..AttributeUsage::default()
    };
    Package {
        name: LAWS_PACKAGE.into(),
        is_library: true,
        doc: Some("Marks a calc as a law of motion.".into()),
        imports: vec![Import::private_star("ScalarValues")],
        members: vec![PackageMember::MetadataDef(MetadataDef {
            name: RATE_OF_DEF.into(),
            is_abstract: false,
            doc: Some(
                "The calc gives the change of the feature per second, in the unit of the feature."
                    .into(),
            ),
            attributes: vec![feature],
            ..MetadataDef::default()
        })],
        ..Package::default()
    }
}

/// The value after `dt_s` of a feature that is `x` now and changes by `rate` per second.
///
/// A rate that is a straight line in the feature (heating, a filter, a tank with a drain) is
/// integrated with its closed form: exact for any step while its other inputs are constant.
/// Others are stepped with the classical Runge-Kutta method, in parts that the rate allows.
pub fn integrate(x: f64, dt_s: f64, mut rate: impl FnMut(f64) -> f64) -> f64 {
    let at_x = rate(x);
    if dt_s <= 0.0 || at_x == 0.0 || !at_x.is_finite() {
        return x;
    }
    // Two more points on the way, far enough apart to tell the slope.
    let h = (at_x * dt_s).abs().max(x.abs() * 1e-3).max(1e-9);
    let (above, below) = (rate(x + h), rate(x - h));
    let slope = (above - below) / (2.0 * h);
    let scale = above.abs().max(below.abs()).max(at_x.abs());
    let is_line = (above + below - 2.0 * at_x).abs() <= 1e-9 * scale;
    if is_line {
        let grown = slope * dt_s;
        // exp(z) - 1 over z, which is 1 at z = 0.
        let factor = if grown.abs() < 1e-12 {
            1.0
        } else {
            math::expm1(grown) / grown
        };
        return x + at_x * dt_s * factor;
    }
    let parts = (slope.abs() * dt_s * 20.0).ceil().clamp(4.0, 10_000.0);
    let step = dt_s / parts;
    let mut y = x;
    for _ in 0..parts as u32 {
        let k1 = rate(y);
        let k2 = rate(y + step / 2.0 * k1);
        let k3 = rate(y + step / 2.0 * k2);
        let k4 = rate(y + step * k3);
        y += step / 6.0 * (k1 + 2.0 * k2 + 2.0 * k3 + k4);
    }
    y
}

#[cfg(test)]
mod tests {
    use super::integrate;

    #[test]
    fn a_line_is_exact_for_any_step() {
        let cool = |t: f64| (60.0 - t) / 4.0;
        let exact = 60.0 - 35.0 * crate::math::exp(-10.0 / 4.0);
        let one = integrate(25.0, 10.0, cool);
        let many = (0..1000).fold(25.0, |x, _| integrate(x, 0.01, cool));
        assert!((one - exact).abs() < 1e-10, "{one} {exact}");
        assert!((many - exact).abs() < 1e-9, "{many} {exact}");
        assert_eq!(integrate(1.0, 3.0, |_| 2.0), 7.0);
        assert_eq!(integrate(60.0, 3.0, cool), 60.0);
    }

    #[test]
    fn a_curve_is_close() {
        // dx/dt = x (1 - x) from 0.1 for 5 s
        let exact = 1.0 / (1.0 + 9.0 * crate::math::exp(-5.0));
        let x = integrate(0.1, 5.0, |x| x * (1.0 - x));
        assert!((x - exact).abs() < 1e-4, "{x} {exact}");
        // Torricelli: d sqrt(h)/dt is constant.
        let h = integrate(4.0, 1.0, |h| -h.max(0.0).sqrt());
        assert!((h - 2.25).abs() < 1e-6, "{h}");
    }
}
