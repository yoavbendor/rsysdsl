---
title: SKID-B1/ICD
aliases:
- SKID-B1/ICD
source: file:///corpus/Shared%20Documents/Interfaces/SKID-B1/ICD.xlsx
indexed_uri: file:///corpus/Shared%20Documents/Interfaces/SKID-B1/ICD.xlsx
source_type: excel
status: ok
sections: 1
doc_sha256: 4082deee973f95b757ad6f058c6198ad1de76e6630d76ad833bf3658694649f1
tags:
- docmem
- docmem/status/ok
- docmem/source/excel
---

> [!info] Source
> [Open original ↗](file:///corpus/Shared%20Documents/Interfaces/SKID-B1/ICD.xlsx) · status `ok`

## Worksheet Signals

Inferred header row: 1 (verify against the workbook).

**Worksheet Signals**

| Row | A — Signal | B — From | C — To | D — Bus | E — Rate | F — Supply voltage | G — Supply current |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2 | PumpSpeedCmd | Pump controller | Coolant pump | CAN | 1 Mbps | 24 V | 3.2 A |
| 3 | PressureFeedback | Pressure sensor | Pump controller | Analog | 4-20 mA | 24 V | 0.02 A |
