#!/usr/bin/env python3
"""Writes an `.msysml` model of a tree of N heated modules (default 50): gen_model.py [N] > pack.msysml

Each module has two laws (temperature with conduction and radiation, energy), a controller with four modes and a limit.
The modules form a tree: each holds up to two others, is warmed by them, and adds the power that they draw to its own.
No two modules have the same numbers.
"""
import sys

N = int(sys.argv[1]) if len(sys.argv) > 1 else 50

MODULE = """
  part M{i} {{
    attr temp = {start:.1f} [K]
{inside}    attr outside = 293.0 [K]
    attr around = outside{warmth} [K]
    attr drawn = power{draws} [W]
    attr power = 0.0 [W]
    attr energy = 0.0 [J]
    attr rated = {rated:.1f} [W]
    attr loss = {loss:.2f} [W/K]
    attr radiation = {radiation:.3f} [W]
    attr capacity = {capacity:.1f} [J/K]
    attr hot = {hot:.1f} [K]
    attr cool = {cool:.1f} [K]
    attr pause = {pause:.1f} [s]
    attr longest = {longest:.1f} [s]
    attr cycles = 0.0 [1]
    exhibit Mode{i}
    satisfy Limit{i} id: "T-{i}" (bind actual = temp)
  }}
  calc heat{i}(temp: K, around: K, power: W, loss: W/K, radiation: W, capacity: J/K) -> K/s (rate_of: M{i}::temp) {{
    let lost = loss * (temp - around);
    let radiated = radiation * (pow(temp / 300.0 [K], 4.0) - pow(around / 300.0 [K], 4.0));
    (power - lost - radiated) / capacity
  }}
  calc use{i}(power: W) -> W (rate_of: M{i}::energy) {{ power }}
  action Off{i}(m: &mut M{i}) {{ m.power = 0.0 }}
  action Full{i}(m: &mut M{i}) {{ m.power = m.rated }}
  action Half{i}(m: &mut M{i}) {{ m.power = m.rated * 0.5 }}
  action Count{i}(m: &mut M{i}) {{ m.cycles = m.cycles + 1.0 }}
  state Mode{i} on M{i} {{
    initial Waiting
    mode Waiting entry: Off{i}
    mode Heating entry: Full{i}
    mode Gentle entry: Half{i}
    mode Resting entry: Off{i}
    after pause from Waiting -> Heating
    when temp >= hot from Heating -> Resting effect: Count{i}
    after longest from Heating -> Gentle
    when temp >= hot from Gentle -> Resting effect: Count{i}
    when temp <= cool from Resting -> Heating
  }}
  req Limit{i} "T-{i}" @rationale("generated") {{
    attr actual = 293.0 [K]
    attr limit = {limit:.1f} [K]
    require actual <= limit
  }}"""


def module(i: int) -> str:
    held = [k for k in (2 * i, 2 * i + 1) if k <= N]
    return MODULE.format(
        i=i, inside="".join(f"    part m{k} : M{k}\n" for k in held),
        warmth="".join(f" + (m{k}.temp - outside) * 0.2" for k in held),
        draws="".join(f" + m{k}.drawn" for k in held), start=290 + i % 7, rated=200 + 13 * (i % 11), loss=1.5 + 0.07 * (i % 13), radiation=20 + 1.1 * (i % 5),
        capacity=400 + 17 * (i % 17), hot=340 + i % 9, cool=325 + i % 6, pause=1 + 0.7 * i, longest=60 + 3 * (i % 10),
        limit=360 + i % 4)


SUPPLY = f"""
  part Pack {{
    part m1 : M1
    satisfy Supply id: "P-1" by m1 (bind drawn = m1.drawn)
  }}
  req Supply "P-1" @rationale("generated") {{
    attr drawn = 0.0 [W]
    attr limit = {400 * N}.0 [W]
    require drawn <= limit
  }}"""

print("pkg HeatedPack {" + "".join(module(i) for i in range(1, N + 1)) + SUPPLY + "\n}")
