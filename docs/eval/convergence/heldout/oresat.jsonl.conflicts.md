# Conflicts skipped: oresat (held-out set)

## 1. Battery pack energy (38 Wh vs 37 Wh)

- OreSat0.md:178: + 2x 2S1P packs of 18650 Li Ion cells (2x 7.2Vnom @ 2.6 Ah = 38 Wh of storage)
- CubeSat Subsystems.md:111: Each battery card has two independent battery packs on it. Each pack is 2 Lithium Ion 18650 cells in series, so a card gives us a capacity of 7.2 V (nominal)  at 5.2 Ah = 37 Wh. Our battery cards also have fuel gauging, current and voltage monitoring, and carry the inhibit and battery disconnect switches.

The two pages give different energy figures for the same battery card (2 x 2.6 Ah packs and 38 Wh in OreSat0; 5.2 Ah and 37 Wh per card in CubeSat Subsystems). Skipped: the battery energy fact, and the 7.2 V figure with it.

## 2. C3 processor (CSV says octavo; page says ARM Cortex M4)

- CubeSat Subsystems.md:123: ARM Cortex M4 on board computer, 16 GB eMMC memory, rad hard watchdog timer, deployment circuits, UHF transceiver radio, L band receiver, and OreSat Power Domain controller... all on one board.
- oresat0-cards.csv.md:25 (the same c3 row in oresat0_5-cards.csv.md and oresat1-cards.csv.md): processor "octavo".

Skipped: every C3 processor fact.

