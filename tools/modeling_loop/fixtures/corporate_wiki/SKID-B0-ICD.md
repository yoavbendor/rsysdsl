---
title: SKID-B0/ICD
aliases:
- SKID-B0/ICD
source: file:///corpus/Shared%20Documents/Interfaces/SKID-B0/ICD.xlsx
indexed_uri: file:///corpus/Shared%20Documents/Interfaces/SKID-B0/ICD.xlsx
source_type: excel
status: ok
sections: 1
doc_sha256: 1396a3c2e38a06658c00d0f53410e3c88e7b7ab5dc3f3d2afb0e9170028f3785
tags:
- docmem
- docmem/status/ok
- docmem/source/excel
---

> [!info] Source
> [Open original ↗](file:///corpus/Shared%20Documents/Interfaces/SKID-B0/ICD.xlsx) · status `ok`

## Worksheet Signals

Inferred header row: 1 (verify against the workbook).

**Worksheet Signals**

| Row | A — Signal | B — From | C — To | D — Bus | E — Rate | F — Supply voltage | G — Supply current |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 2 | PumpSpeedCmd | Pump controller | Coolant pump | CAN | 500 kbps | 24 V | 2.5 A |
| 3 | PressureFeedback | Pressure sensor | Pump controller | Analog | 4-20 mA | 24 V | 0.02 A |
