package R {
    private import ScalarValues::*;

    part def Car {
        attribute m : Real = 1.0;
    }

    requirement def MaxMass {
        attribute limit : Real = 5.0;
    }

    requirement def Outer {
        doc /* Has one in it. */
        attribute n : Integer = 1;
        requirement inner : MaxMass {
            :>> limit = 7.0;
        }
        requirement free {
            doc /* Free. */
        }
    }

    requirement <'R-1'> light : MaxMass {
        doc /* Light. */
        :>> limit = 4.0;
    }

    requirement both[2] : MaxMass :> light;

    requirement spec {
        subject car : Car;
        requirement <'R-2'> a : MaxMass {
            doc /* A. */
            :>> limit = 3.0;
        }
        requirement b[1..*] : MaxMass :> light;
        requirement c {
            requirement d : MaxMass;
            requirement <'R-4'> k {
                requirement l : MaxMass {
                    doc /* L. */
                }
            }
        }
        satisfy a by car;
        satisfy c by car;
        satisfy MaxMass by car;
        satisfy requirement s : MaxMass by car;
    }

    part def Fleet {
        part car : Car;
        requirement <'R-3'> e : MaxMass {
            doc /* E. */
            :>> limit = 2.0;
        }
        requirement f {
            doc /* F. */
        }
        requirement g {
            subject car : Car;
            requirement h : MaxMass;
        }
        requirement same : MaxMass;
        satisfy same;
        satisfy light;
    }

    verification def Weigh {
        doc /* On a scale. */
        subject car : Car;
        objective {
            verify requirement : MaxMass;
            verify light;
        }
    }

    part fleet : Fleet {
        satisfy light by car;
    }
}
