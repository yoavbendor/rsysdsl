---
title: System Specification
aliases:
- System Specification
source: file:///corpus/Shared%20Documents/Engineering/Drafts/System%20Specification.html
indexed_uri: file:///corpus/Shared%20Documents/Engineering/Drafts/System%20Specification.html
source_type: other
status: ok
sections: 7
doc_sha256: 3698c429d3394f9a98e31416992b8bac9f43a80ce6317bd2d149aeb21e9ac407
tags:
- docmem
- docmem/status/ok
- docmem/source/other
- docmem/revision/draft
revision_status: draft
---

> [!info] Source
> [Open original ↗](file:///corpus/Shared%20Documents/Engineering/Drafts/System%20Specification.html) · status `ok`

> [!caution] Draft revision
> The folder or the document's own status line marks this as a draft revision: a value here may not be the current one.

# System Specification

- Engineering space

- Recently viewed

# System Specification

Revision D · 2026-12-01 · Status: Draft · Owner: Systems team

## Overview

The Coolant Skid circulates coolant through a heat exchanger. It is built in two variants, SKID-B0 and SKID-B1, which share the pump controller, the pressure sensor and the control cabinet.

## Variants

| Parameter | SKID-B0 | SKID-B1 |
| --- | --- | --- |
| Coolant pump motor power | 3.0 kW | 4.0 kW |
| Flow rate | 120 L/min | 160 L/min |
| Skid mass | 210 kg | 245 kg |
| Control bus | CAN 500 kbps | CAN 1 Mbps |

## Pump controller

The pump controller power is 48 W at 24 V. Operating temperature: -20 °C to 50 °C.

The pump controller commands the coolant pump speed over the control bus.

## Pressure sensor

The pressure sensor measures 0 to 10 bar with an accuracy of 0.5 % and reports on a 4-20 mA loop.

## Operating modes

The skid starts in Standby. On a start command it enters Priming; when the outlet pressure reaches 2 bar it enters Running. If the pressure exceeds 6 bar, the controller stops the pump within 200 ms (Safe stop).

Proposed: raise the controller power budget.

> [!links]- Outgoing links (1)
> - file:///eng (not in the corpus)
