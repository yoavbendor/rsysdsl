# Apollo crewed flight configurations (source text for the model)

Source: NASA Apollo mission reports and the Apollo Program Summary Report (JSC-09423), rounded.
Use only what is stated here; anything not stated is a TBD with a reason.

## Hardware

- **Command Module (CM)**: crew cabin, the only part that returns to Earth. Mass about 5,560 kg.
- **Service Module (SM)**: propulsion (Service Propulsion System), power (fuel cells), consumables.
  Mass about 23,200 kg fueled. On Apollo 15, 16 and 17 the SM carried a **Scientific Instrument
  Module (SIM) bay** with orbital cameras and sensors; earlier SMs had none.
- **Launch Escape System (LES)**: tower on top of the CM, pulls the CM away in a launch abort.
  Mass about 4,200 kg. Flown on every crewed flight.
- **Lunar Module (LM)**: descent stage and ascent stage. Mass about 15,100 kg (Apollo 11).
  The **extended J-class LM** of Apollo 15-17 had larger descent-stage tanks and consumables for a
  surface stay of about three days and could carry the rover; mass about 16,400 kg.
- **Lunar Roving Vehicle (LRV)**: carried folded on the J-class LM descent stage. Mass about 210 kg.
- **Saturn IB launch vehicle**: first stage **S-IB**, second stage **S-IVB**, topped by the
  **Instrument Unit (IU)** (guidance ring).
- **Saturn V launch vehicle**: first stage **S-IC**, second stage **S-II**, third stage **S-IVB**
  (a restartable version that performs translunar injection), topped by the **Instrument Unit**.
- Every crewed flight therefore had: CM, SM, LES, S-IVB, IU. The S-IVB is connected to the IU,
  and the spacecraft (CSM, and the LM when carried) sits on top of the IU.
- The CM and SM are joined (the CSM): the SM feeds the CM power and oxygen.
- When an LM is carried, the CSM docks with it (CM docking probe to LM drogue).
- Apollo 8 carried no LM (a ballast test article in its place, LTA-B).

## Mission types and flights

| Type | Flights | Launch vehicle | LM | Destination | Notes |
|---|---|---|---|---|---|
| C  | Apollo 7 | Saturn IB | none | Earth orbit | first crewed CSM flight |
| C' | Apollo 8 | Saturn V | none | lunar orbit | first crewed lunar orbit |
| D  | Apollo 9 | Saturn V | standard LM | Earth orbit | LM tested in Earth orbit |
| F  | Apollo 10 | Saturn V | standard LM | lunar orbit | landing dress rehearsal, no landing |
| G  | Apollo 11 | Saturn V | standard LM | lunar surface | first landing |
| H  | Apollo 12, 13, 14 | Saturn V | standard LM | lunar surface | precision landings, surface experiments |
| J  | Apollo 15, 16, 17 | Saturn V | extended J-class LM | lunar surface | LRV, SIM bay in the SM, ~3-day stay |

Rules the program followed: an LM was only flown on a Saturn V; a lunar landing needs an LM; the
LRV was only carried by the extended J-class LM; the Saturn IB and the Saturn V lower stages never
fly together.
