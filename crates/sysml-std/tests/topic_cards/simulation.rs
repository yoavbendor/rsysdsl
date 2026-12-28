#[sysml::package(name = "TankRun")]
#[sysml::import("SI::*")]
pub mod tank_run {
    use super::*;

    #[sysml::item]
    pub struct StartPressed {}

    #[sysml::part]
    #[sysml::exhibit(name = "mode", state = TankMode)]
    pub struct Tank {
        /// Changes during the run, so a plain number with a unit.
        #[sysml::attr(default = 0.0, unit = "m")]
        pub level: f64,
        #[sysml::attr(default = 2.0, unit = "m")]
        pub full_level: f64,
        #[sysml::attr(default = 0.0, unit = "m/s")]
        pub inflow: f64,
        #[sysml::attr(default = 90.0, unit = "s")]
        pub longest_fill: f64,
    }

    /// The law: how fast the level rises. It also makes `rising_step(&mut tank, dt_s)`.
    #[sysml::calc(rate_of = Tank::level)]
    pub fn rising(tank: &Tank) -> f64 {
        tank.inflow
    }

    #[sysml::action]
    pub fn open_valve(tank: &mut Tank) {
        tank.inflow = 0.05;
    }

    #[sysml::action]
    pub fn close_valve(tank: &mut Tank) {
        tank.inflow = 0.0;
    }

    #[sysml::state(subject = Tank)]
    pub enum TankMode {
        #[sysml::initial]
        #[sysml::transition(on = StartPressed, to = Filling)]
        Idle,
        #[sysml::entry(open_valve(subject))]
        #[sysml::exit(close_valve(subject))]
        #[sysml::transition(when = subject.level >= subject.full_level, to = Idle)]
        #[sysml::transition(after = subject.longest_fill, to = Fault)]
        Filling,
        Fault,
    }
}

#[test]
fn the_tank_fills_and_the_valve_closes() {
    use tank_run::*;
    let mut tank = Tank::default();
    let mut mode = Machine::<TankMode>::start(0.0, &mut tank);
    mode.dispatch(0.0, &StartPressed {}, &mut tank);
    for second in 1..=60 {
        rising_step(&mut tank, 1.0);
        mode.advance(f64::from(second), &mut tank);
    }
    assert_eq!(mode.state(), TankMode::Idle);
    assert!(tank.level >= tank.full_level && tank.inflow == 0.0);
}
