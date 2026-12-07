package Robo {
    doc /* Sub-action used inside a performed action. */
    action def Calibrate { doc /* inner step */ }
    action def StartUp {
        doc /* outer action composed of Calibrate */
        action cal : Calibrate;
    }
    part def Robot {
        doc /* performs StartUp */
        perform action startUp : StartUp;
    }
}
