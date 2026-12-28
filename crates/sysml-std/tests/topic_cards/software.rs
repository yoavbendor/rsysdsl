#[sysml::package(name = "RobotSoftware")]
#[sysml::import("SI::*")]
#[sysml::import("SysmlStdSoftware::*")]
pub mod robot_software {
    use super::*;
    use sysml_std::prelude::*;

    #[sysml::part]
    #[sysml::specializes(SwTask)]
    pub struct SteeringTask {
        /// Source: Robot software › Tasks (line 6): "every 10 ms, done within 8 ms, takes at most 3 ms"
        #[sysml::attr(redefines, default = 10.0 * MS, unit = "s")]
        pub period: Quantity<f64>,
        /// Source: Robot software › Tasks (line 6): "done within 8 ms"
        #[sysml::attr(redefines, default = 8.0 * MS, unit = "s")]
        pub deadline: Quantity<f64>,
        /// Source: Robot software › Tasks (line 6): "takes at most 3 ms"
        #[sysml::attr(redefines, default = 3.0 * MS, unit = "s")]
        pub wcet: Quantity<f64>,
    }

    #[sysml::part]
    #[sysml::specializes(SwPartition)]
    pub struct MotionSoftware {
        #[sysml::part]
        pub steering: SteeringTask,
    }

    #[sysml::part]
    #[sysml::specializes(ComputeNode)]
    pub struct MotionComputer {
        /// Source: Robot hardware › Computer (line 2): "two cores"
        #[sysml::attr(redefines, default = 2, dimensionless)]
        pub cores: i64,
        #[sysml::attr(redefines, dimensionless, tbd_value = "highest load not stated")]
        pub max_utilization: f64,
    }

    #[sysml::part]
    #[sysml::allocate(name = "motionOnComputer", from = software, to = computer)]
    pub struct Robot {
        #[sysml::part]
        pub software: MotionSoftware,
        #[sysml::part]
        pub computer: MotionComputer,
    }
}
