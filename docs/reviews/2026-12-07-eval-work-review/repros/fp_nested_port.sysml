package Plant {
    doc /* Port def used only on a nested part usage. */
    port def DataPort { doc /* data */ }
    part def Sensor { doc /* sensor */ }
    part def Rig {
        doc /* rig */
        part board : Sensor {
            part chip : Sensor {
                port d : DataPort;
            }
        }
    }
}
