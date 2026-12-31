package Levels {
    private import ScalarValues::*;
    private import SI::*;
    private import RequirementDerivation::*;
    private import VerificationCases::*;

    part def Drone {
        attribute mass : Real = 5.0 [kg];
    }

    part def Pilot;

    part def Weather {
        attribute windSpeed : Real = 5.0 [m/s];
    }

    concern def Safety {
        doc /* Nobody gets hurt. */
        stakeholder pilot : Pilot;
    }

    requirement def <'R-0'> Light {
        subject d : Drone;
        stakeholder pilot : Pilot;
        actor weather : Weather;
        frame concern : Safety;
        assume constraint { weather.windSpeed <= 12.0 ['m/s'] }
        require constraint { d.mass <= 42.0 [kg] }
    }

    requirement def <'R-1'> Lighter {
        subject d : Drone;
        require constraint { d.mass <= 4.0 [kg] }
    }

    requirement whole : Light;

    requirement share : Lighter;

    #derivation connection {
        end #original ::> whole;
        end #derive ::> share;
    }

    #derivation connection split {
        end #original ::> whole;
        end #derive ::> share;
    }

    part x : Drone {
        satisfy whole;
        not satisfy share;
    }

    part def Glider :> Drone {
        not satisfy requirement : Lighter;
    }

    not satisfy share by x;

    verification def Weigh {
        subject d : Drone;
        objective {
            verify whole;
        }
        return :>> verdict = VerificationCases::PassIf(d.mass <= 42.0 [kg]);
    }
}
