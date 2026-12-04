# Synapse 3 reverse-engineering findings: Razer Blade 15 (2022), PID 0x028A, "Charlotte8"

Scope: static analysis only. No command was sent to hardware. `razer-cli` was not run.
Date: 2026-11-25. Corrected and integrated: 2026-11-26.

## 0. Method and confidence legend

Inputs:

- Decompiled managed code (ilspycmd) in `E:\code\sandbox\synapse-re\src\<Assembly>\`. Paths below are relative to `src\`.
- Synapse's own device log, recorded on this laptop: `C:\ProgramData\Razer\Synapse3\Service\Bin\Devices\Mw\Log\RzCtl_028A.log` (3879 lines, UTF-16) and `...\archive_MW\RzCtl_028A_20261121_163012.log`.
- Static disassembly (Python capstone, 32-bit x86) of the native HID layer `RzCtl_028A.dll` (not decompilable by ilspy). All `0x1000xxxx` addresses below are VAs in that DLL (image base `0x10000000`).
- `DeviceInstance.json` feature flags (`WPFUI\Razer.650_0.UI\Defaults\650\`).
- librazer at `E:\code\sandbox\razer-ctl-src\librazer\src` (cloned `--depth 1`).

Confidence tags used in every table:

| Tag | Meaning |
|---|---|
| **[C#]** | Read directly in decompiled managed code. Certain. |
| **[LOG]** | Observed in Synapse's own log on this laptop. Certain for the value seen. |
| **[NAT]** | Read from `RzCtl_028A.dll` disassembly. Command word, header, parameter-table registration, and native framing are solid. Unresolved semantic mappings remain medium confidence where noted. |
| **[INF]** | Inference. Not verified. |
| **[?]** | Not found. |

Command notation: `0xCCII` = command class `CC`, command id `II`, as in librazer. A "get" is the same class with id `| 0x80` (librazer: `0x0d82` reads what `0x0d02` writes).

## 1. How Synapse builds HID reports for this laptop

### 1.1 Layer stack [C#][NAT]

```
Synapse UI / hub (WPF, REST)                          Razer.650_0.UI, Controller.*, SystemFeaturesPlugin
  -> Configurator.650_0 (Charlotte8FeatureImpl + Features\*)   managed C#
  -> RzCtl_ManagedWrapper.dll  (C++/CLI, class RzCtl_ManagedWrapper, GetParamValue/SetParamValue by NAME)
  -> Service\Bin\Devices\Mw\RzCtl_028A.dll   (native x86 C++, class CRz028ADeviceConfig)   <-- command builder
  -> device-control object (vtable +0x514 "send+get", +0x518 "send") -> hid.dll HidD_SetFeature / HidD_GetFeature
  -> kernel filter driver RzDev_028a.sys (C:\Program Files (x86)\Razer\PID028aDrv\Drivers\x64\...)
  -> EC / firmware
```

- Managed constructs the wrapper per device: `new RzCtl_ManagedWrapper((ushort)VID, (ushort)PID, handle, RAZER_BIN + "\\Devices\\Mw\\")` then `Initialise()`. `Configurator.650_0/Configurator.Features/MwWrapperCommon.cs:23` (also `ConfiguratorFeature.cs:288`). It loads `Devices\Mw\RzCtl_<PID>.dll`, here `RzCtl_028A.dll`.
- Managed code never sees a packet. It calls `SetParamValue("DeviceConfig_<Name>", ref mcStruct)` / `GetParamValue(...)`. The `mc*` structs are in the decompiled `RzCtl_ManagedWrapper\RzCtlMW\` (for example `mcAdvFanModeWattage { byte Id; int mode; }`).
- `RzCtl_028A.dll` exports only `CreateRzDeviceEnum_028A`, `GetProductConfig_028A`, `SetLogContext`. Imports `HID.DLL` (`HidD_SetFeature`, `HidD_GetFeature`, `HidD_GetPreparsedData`, `HidP_GetCaps`), `SETUPAPI`, and `USER32` display APIs (`ChangeDisplaySettingsW`, `EnumDisplaySettingsW`, `QueryDisplayConfig`).
- Raw HID calls: the only callers of `HidD_SetFeature` are at VA `0x10030fae`, `0x10030fd1`, `0x1003105a`, `0x100424e0`; `HidD_GetFeature` at `0x1003abe0` (thunks `0x100509c0` / `0x100509c6`). The native `CProtocol25` transport was decoded: report ID `0x00`, fixed transaction ID `0x1f`, 91-byte HID report (report ID plus a 90-byte packet). The packet is the standard librazer `Packet` (`packet.rs:7-18`) shifted one byte in the HID buffer. CRC is XOR of packet bytes 2..87 inclusive (86 bytes); the response is validated and retried. **[NAT]**.
- Where the DLL builds a laptop command, it fills a small request header and calls the device object:
  - Header (dword): `byte0 = command id`, `byte1 = command class`, `byte2 = data size`, `byte3 = 0`; args follow.
  - Example, VA `0x100036a9`: `mov dword [ebp-0x1c], 0x40d02` = id 0x02, class 0x0d, size 4. Same dword form for `0x30d07` (class 0x0d id 0x07 size 3) and `0x30d01`.
  - Other call sites use `mov eax, 0x0d0c; mov word [..], ax; mov byte [..+2], size`.
  - `vtbl+0x514` is used for reads (id gets `|0x80` on the wire, for example `0x070c` -> librazer's `0x078c`), `vtbl+0x518` for writes. Confirmed by BHO: get handler `0x10005740` uses `0x514` with id `0x12`, set handler `0x10006050` uses `0x518` with id `0x12`; librazer reads `0x0792` and writes `0x0712`.
- Synapse-only transports (not EC HID): display refresh rate (`ChangeDisplaySettings`), brightness hooks, mapping/Fn-lock (`RzDev_028a.sys` key remap), Cirque touchpad (class `CCirqueTrackpad` in the DLL).

### 1.2 Charlotte 8 native modules (not decompiled)

`C:\ProgramData\Razer\Synapse3\Service\Bin\Devices\Charlotte 8\Bin\`: `RSy3_PerformanceMode.dll` (mixed C++/CLI; ilspy shows only `PerformanceModeResolver`, native `PerformanceMode_SetModeType` / `SetManualFanMode` / `SetAutoFanMode` / `GetManualFanSpeedRange` / `GetFanControlType` hidden), `RSy3_GenericFeature.dll` (JSON params), `RSy3_FunctionSwitch.dll`, `RSy3_PowerManagement.dll`, `RSy3_SystemLighting.dll`, `RSy3_LightingPwrState.dll`, `RSy3_DeviceStatus.dll`, `RSy3_DriverMode.dll`, `RSy3_GameMode.dll`, `RSy3_MappingBaseV2M.dll`, `RSy3_MappingV2.dll`, `RSy3_KeyboardKeys.dll`. The tPerfModeType -> EC mode byte mapping lives in `RSy3_PerformanceMode.dll` native code. **[?]**

### 1.3 Native parameter table (decoded)

The DLL's parameter table begins at VA `0x1006a200`, with stride `0x3c`: message ID at `+0x00`, type at `+0x04`, payload size at `+0x08`, and name at `+0x10`. An earlier draft treated `0x1006a1d0` as the table base and claimed the ids were offset; that claim was wrong and has been removed. Handler registrations and parameter names use this layout consistently.

## 2. Feature inventory for Charlotte8 / 650 (what Synapse implements)

Feature list actually registered for the device: `Configurator.650_0/Configurator.Charlotte8/Charlotte8FeatureList.cs:32-52`: FeatureMode, UISettings, DefaultMappings, LedPowerState, ChromaSDK, LightingEffects, Profile, GamingMode, Mappings, **FunctionSwitch, SystemLighting, SystemLedPowerSettings, PowerPerformanceMode, Wattage, VGA, Charger**, JsonFeature, plus four capability GUIDs resolved in `Contract.Common/Contract.Common/CommonFeatures.cs`: `SystemLaptopDevice` (95B9B10E...), `ModernStandby` (5BC1BDEA...), `TouchPadSettings` (C169C841...), `RequiresFirmwareVersion` (EF2A2F6E...).

Not registered for 650, so not part of this laptop: FanControl (`Contract.System.FanControl`: legacy `FanMode {Quiet, Cool, Balanced}`), PowerSavingsRefreshRate, PerformanceMode as a standalone feature (only wrapped by PowerPerformanceMode), and all `Controller.{Battery, Device, LowPowerMode, PowerManagement, PowerSecurity, PowerSource, PowerSwitch, FWBasicLighting, LogoLightingEffect, LightingEffects, LightingEffectsMultiRegion}` REST controllers (they target peripherals: OLED dim, mouse battery, etc.; `Controller.PowerManagement` actions are `setoled*`).

### 2.1 Summary table

Status legend: HAS = librazer implements it; PARTIAL; MISSING.

| # | Feature | Synapse param / path | HID cmd (class+id) | Args / ranges | librazer | Evidence |
|---|---|---|---|---|---|---|
| 1 | Device mode (Synapse takes control) | `DeviceConfig_DeviceMode {deviceMode, restoreExitEffect}`: set 1 on start, 0 on exit | **[INF]** `0x0004` / get `0x0084` | log: `DeviceMode:0x1 (Synapse)`, `0x0 (Default)` | PARTIAL: `0x0004`/`0x0084` as `LightsAlwaysOn` (`command.rs:540-566`, `types.rs:94-97`); note says it is really Driver/Normal mode | LOG `RzCtl_028A.log` "DeviceMode"; C# `Charlotte8FeatureImpl.cs:394-517` |
| 2 | Performance mode set | `DeviceConfig_PerformanceMode` (mcMode.mode 0..5) | `0x0d02`, size 4; per zone 1 and 2 | modes (by name table) 0 balanced, 1 gaming, 2 productivity, 3 ultrabook, 4 custom, 5 silent | HAS (`command.rs:34-47,69-71`); enum `types.rs:19-26` has Performance=2, Battery=6, Hyperboost=7 that Synapse does not name | NAT `0x10003680`; name switch `0x10011d10` |
| 3 | Performance mode get | `GetParam` (fan byte must be auto for the FanMode path) | `0x0d82` | args `[zone,mode,fan]` | HAS (`command.rs:80-116`) | NAT `0x10002d3b` |
| 4 | Supported-mode list | `DeviceConfig_FanModeList {modeList[10], size}` | `0x0d8c` (id `0x0c`, size 1) | response byte bits 0-4 -> modes 0,1,2,3,4 (table `0x1006f3f8` = 0,1,2,3,4) | **MISSING** | NAT `0x10022080` |
| 5 | Fan auto / manual | `DeviceConfig_FanMode`, `ManualFanMode {byte fanMode, uint fanSpeed}` | auto: `0x0d02` fan byte 0; manual RPM: `0x0d01` size 3, value = rpm/100, zones 1 and 2 | RPM multiple of 100 (`fanSpeed * 0x51eb851f >> 5` = /100) | HAS (`command.rs:134-178`, `types.rs:35-38`) | NAT `0x100038ae`..`0x100038d8`, `0x10003780` |
| 6 | Fan RPM range per mode | `DeviceConfig_ManualFanSpdRange {fanMode,min,max,default}` | `0x0d83`, request size 12; enumerated after transient `0x0d02` mode writes | LOG values in 3.2; exact 12-byte field semantics still open | PARTIAL: one range `descriptor.rs:165-180` (3500-5000) | NAT `0x10002e39`; C# `PerformanceModeFeature.cs:281-392`; LOG |
| 7 | Fan actual RPM | `DeviceConfig_FanCurrentSpeed` | `0x0d88`, size 3 | | HAS (`command.rs:218-222`) | NAT `0x100032c6` |
| 8 | Fan setpoint read | | `0x0d81` | | HAS (`command.rs:180-184`) | NAT `0x10003780` |
| 9 | Max fan | **not exposed by Synapse for 650** (`Wattage.IsMaxFanEnabled` exists, never used in Charlotte8) | EC bit `0x070f` bit `0x02` per librazer | | HAS (`command.rs:243-284`); answers NotSupported on this EC (PLAN.md section 2) | C# grep: `IsMaxFanEnabled` only in `Contract.System.Wattage/Wattage.cs` |
| 10 | CPU / GPU boost ("Wattage") | `DeviceConfig_AdvFanModeWattage {byte Id(1=CPU,2=GPU), int mode}` | set `0x0d07` size 3, get `0x0d87` | mode 0 Low, 1 Med, 2 High, 3 Extreme, 4 Overclock; only valid in Custom | HAS (`command.rs:49-67,118-133`); `GpuBoost` only 0-2 (`types.rs:56-61`) | C# `WattageFeature.cs:108-150,196-235`; NAT `0x10003a2b`, `0x10003290` |
| 11 | "CPUBoostControl" (JSON generic param) | `{"Param":"CPUBoostControl"}`; get returns raw byte | `0x070f` size 1 / get `0x078f` | whole byte exposed | PARTIAL: only the max-fan bit (`command.rs:261-284`) | NAT `0x10005890`, `0x10006370` |
| 12 | Battery Health Optimizer (charge limit) | JSON `setbatterychargelimiter {status, limit}` -> param `BatteryChargeLimiter {status, value}` | `0x0712` / get `0x0792`, size 1 | bit 7 = enable, bits 0-6 = percent; **UI offers 50,55,60,65,70,75,80 (default 80)** | HAS (`command.rs:568-660`, `types.rs:117-134`); librazer allows 50..100 | C# `Charlotte8FeatureImpl.cs:1638-1648`; `Razer.Synapse3.ViewModels/BatteryChargeLimiterVM.cs:145`; NAT `0x10005740`, `0x10006050` |
| 13 | Full-charge one-time override | `SupportFullChargeOverridden` flag | **n/a on 650** (flag absent from `DeviceInstance.json`) | | n/a | `BatteryChargeLimiterVM.cs:187`; JSON |
| 14 | Charger / adapter level | `DeviceConfig_AdapterLevel {isLowPower, currentWattage, recommendedWattage}` | `0x078c` (read `0x070c` in DLL), request size 2 | response `[currentCode, recommendedCode]` -> wattage table below; `isLowPower = current < recommended`; 2000 ms sleep before the read | PARTIAL: `get_power_source` (`command.rs:225-229`, `types.rs:342-401`) | NAT `0x10021470`; table `0x1005ec14` |
| 15 | Power source (AC/battery) | Windows `SystemInformation.PowerStatus` + adapter callback | not an EC read in Synapse | | HAS via `0x078c` | C# `Charlotte8FeatureImpl.cs:1327-1338` |
| 16 | GPU mode (MUX Hybrid/Discrete/DDS) | `DeviceConfig_VGAInformation` (mcMode 0 Hybrid, 1 Discrete, 2 DDSonly) + `DeviceConfig_SupportedFlag` | get `0x0d89` (DLL `0x0d09` read), set `0x0d09` size 2 **[NAT, medium]**; support flag `0x0d8b` or a Windows display-adapter query | needs restart (UI `IsRestartPopUpVisible`) | **MISSING** | C# `VGAFeature.cs:36-93`; NAT `0x10023ca0`, `0x10025210`, `0x10023af0`, `0x100032cf` |
| 17 | DDS SKU flag | `DeviceConfig_IsDDSSKu` via JSON | **[?]** | `mode==1` -> DDS SKU | MISSING | C# `Charlotte8FeatureImpl.cs:1429-1459` |
| 18 | Screen refresh rate | JSON `RefreshRate {rate}` | Windows `ChangeDisplaySettingsW`, not HID | list by SKU letter (3.7) | MISSING (`panel.rs` is Mini-LED only) | C# `Charlotte8GPURefreshRate.cs:19-66`; DLL imports |
| 19 | Touchpad enable | JSON `TouchpadStatus {status}` | Cirque touchpad via driver control interface, not EC | | MISSING | C# `Charlotte8FeatureImpl.cs:1617-1625`; DLL RTTI `CCirqueTrackpad` |
| 20 | Fn lock / media-key mode | `FunctionSwitch {FNKeyState, MediaKeyState}` | **software**: `_mappingFunctionLockResolver.SetFunctionLock` (key remap in `RzDev_028a.sys`) | | MISSING | C# `FunctionSwitchFeature.cs:46-60`; `Contract.System.FunctionSwitch/FunctionSwitch.cs` |
| 21 | Keyboard backlight brightness | `Lighting_Brightness {ledid, brightness 0..100}` | `0x0303` set / `0x0383` get, args `[1,5,value]` (librazer) | ledid 5 = backlight (log: `ledid:5 brightness:100`); ledid 0 = all | HAS (`command.rs:424-434`) | LOG; librazer |
| 22 | Keyboard effects | `Lighting_Effect {LEDID, class, effect, mode, mode2, speed, matrix, RGB, RGB2}` | `0x0f02` / `0x0f82` per librazer; DLL has `0x0f02/0f03/0f04/0f08` wrappers | effects in `DeviceInstance.json`: static, breathing, spectrum, reactive, wave, ripple, fire, starlight, audiometer, ambient, colorwheel | PARTIAL: Off/Spectrum/Wave/Breathing only (`types.rs:82-87`, `command.rs:464-510`) | JSON; LOG |
| 23 | Per-key / custom frame | `Lighting_CustomFrame`, `Lighting_RegionInfo2` (log: region 0, 80 indices) | `0x030a` / `0x030b` (librazer) | 80 indices | HAS (`command.rs:512-535`) | LOG; NAT `0x10037240`, `0x100376d0` |
| 24 | Logo | `LEDID_LOGO`, effects static/breathing/off | `0x0300`/`0x0302`/`0x0303`, args `[1,4,x]` | | HAS (`command.rs:377-421`) | LOG; librazer |
| 25 | System LED power policy | `SystemLighting`, `SystemLedPowerSettings`: brightness per power state, turn off below N % battery | **software policy**, applies `Lighting_Brightness` | `TurnOffOnBatteryLevel {State, Percentage default 50}` | MISSING (app-level rule) | C# `SystemLightingFeature.cs:201-268`; `Contract.System.Lighting/.../TurnOffOnBatteryLevel.cs` |
| 26 | Perf mode per power source | `PowerPerformanceMode {OnBattery, PluggedIn}` | software, uses 2, 5, 10 | on battery only Balanced / Ultrabook / Balanced_DC; low-wattage adapter forces Balanced auto | PARTIAL (`guard.rs:19-37` weak-charger clamp) | C# `SFPowerFeature.cs:223-297` |
| 27 | Hotkey cycle | Fn+key event -> cycle Balanced -> Silent -> Custom (plugged in, adapter not low-wattage) | software | | MISSING (app) | C# `Charlotte8FeatureImpl.cs:1489-1535` |
| 28 | Refresh-rate hotkey | cycles the "Hybrid" list | software + Windows API | | MISSING (app) | C# `Charlotte8FeatureImpl.cs:239-273` |
| 29 | Game mode (Win-key lock) | `GamingMode` | driver | | MISSING | `Charlotte8FeatureImpl.cs:461-470` |
| 30 | BIOS/EC firmware update | notification only (`BIOSMinVersion 2.2.0.0`, `ECMinVersion 1.3.0.0`) | updates delivered by Razer Central, not by this stack | | out of scope, do not implement | `DeviceInstance.json` |

### 2.2 Perf-mode semantics (Synapse `PerformanceModeType`)

`Contract.System.PerformanceMode/.../PerformanceModeType.cs`: Gaming_Opt=3, VR_Opt=4, Balanced=5, Ultrabook=6, Productivity=7, Gaming=8, Custom=9, Silent=10, Balanced_DC=11.

`RSy3_PerformanceMode/Resolver/PerformanceModeResolver.cs:155-231`:

- Types 3, 4 (Gaming_Opt, VR_Opt): `PerformanceMode_SetModeType` only.
- Types 5-9: first set the fan (`SetAutoFanMode` if `Auto==1`, else `SetManualFanMode(rpm)`), then `SetModeType`.
- Types 10, 11 (Silent, Balanced_DC): `SetAutoFanMode`, then `SetModeType`.
- The type -> EC byte mapping is native (`RSy3_PerformanceMode.dll`). The only evidence is the string table in `RzCtl_028A.dll` (switch at `0x10011d10`, index -> name): 0 `mode_balanced`, 1 `mode_gaming`, 2 `mode_productivity`, 3 `mode_ultrabook`, 4 `mode_custom`, 5 `mode_silent`. **[INF]** that this index is the `0x0d02` mode byte (agrees with librazer for 0, 4, 5; librazer's `Performance=2` is "productivity", `Battery=6`/`Hyperboost=7` have no Synapse name on this PID).

Behaviours worth copying (all **[NAT]**/**[C#]**):

1. After writing `0x0d02`, Synapse sleeps 200 ms (`Sleep(0xc8)`) and, if the new mode is Custom (4), reads the boost for cluster 1 and 2 (`0x0d87`) and writes the same values back with `0x0d07`. VA `0x100036c1`-`0x1000375a`. Re-asserts the boost after the mode change.
2. `0x0d02` is written for zone 1, then zone 2.
3. On battery: `Balanced` with `Auto=1`, `Ultrabook` with `Auto=1`, or `Balanced_DC` only (`PowerPerformanceModeFeature.cs:198-212`, `SFPowerFeature.cs:259-297`). On battery with mode Custom the code sets Wattage CPU=Med, GPU=Med (`PerformanceModeFeature.cs:139-155`).
4. On AC with low-wattage adapter (`isLowPower==1`): force Balanced auto (`SFPowerFeature.cs:225-236`).
5. Hotkey cycle order Balanced -> Silent -> Custom (`Charlotte8FeatureImpl.cs:1516-1525`).
6. On Synapse exit (`FeatureMode` 4, `Charlotte8FeatureImpl.cs:447-515`): Blade (Edition 0) -> Balanced; Tensorbook (Edition 130) -> Custom with CPU Extreme + GPU High (`:471-497`).
## 3. Per-feature detail

### 3.1 Device mode and startup handshake

- Log sequence on connect [LOG]: `DeviceConfig_DeviceMode` set to `0x1 (Synapse)`, later `0x0 (Default)` (11 sets in the log). Also `InputHook_Enable` TRUE/FALSE (55), `InputHook_Purge`, `Mapping_Enable`, `Mapping_ClearMap` (834) and `Mapping_Map` (852): Synapse loads the Fn/hotkey remap table into `RzDev_028a.sys`. Struct: `mcDeviceMode { uint deviceMode; int restoreExitEffect; }`.
- librazer's `0x0004` (`command.rs:540-566`) is the same "device mode" command (Driver 0x03 / Normal 0x00). Whether Synapse's value `1` maps to wire `0x03` is **[?]**.
- Firmware version reported by the DLL: `FW: 1.2.0.0` [LOG]. `FirmwareVersionRequiredToUpdate 1.2.0.0`, `BIOSMinVersion 2.2.0.0`, `ECMinVersion 1.3.0.0` (`DeviceInstance.json`).

### 3.2 Fan control

- Param structs (decompiled `RzCtl_ManagedWrapper\RzCtlMW`): `mcMode {mode}`, `mcManualFanMode {byte fanMode; uint fanSpeed}`, `mcManualFanSpeedRange {byte fanMode; uint fanSpeedMin, fanSpeedMax, fanSpeedDefault}`, `mcFanModeList {byte[10] modeList; uint modeListSize}`, `mcFanControl {int control}`.
- Units: RPM in the API; EC unit is rpm/100 (`0x0d01` byte = rpm/100). Zones 1 and 2 are both written (`0x100038ae`-`0x100038d8`).
- Fan *control type* (`FANCONTROL_AUTO`, `FANCONTROL_FORCE_AUTO`, `FANCONTROL_MANUAL` strings in the DLL; `fanControlType == 2` means forced auto) raises `FanForcedAutoChanged` (`SFPerformanceFeature.cs:135-165`, `PerformanceModeResolver.cs:eFTCbEvent 13`). EC source command **[?]** (possibly `0x0d03` size 12 read, see 3.8 and Unknowns).
- Per-mode manual RPM ranges Synapse reported on this laptop [LOG] (`Get DeviceConfig_ManualFanSpdRange`):

| Mode | min | max | default |
|---|---|---|---|
| mode_balanced | 3400 | 5200 | 4100 |
| mode_ultrabook | 2000 | 5300 | 3100 |
| mode_gaming | 4000 | 5300 | 4600 |
| mode_productivity | 4000 | 5300 | 4600 |
| mode_custom | 3900 | 5200 | 4400 |

  librazer uses one range (3500-5000) at `descriptor.rs:179`. The Synapse numbers come from the EC or a native table; no 5300 / 3400 constant exists in `RzCtl_028A.dll` data, so the source is not a hard-coded table in that DLL. Synapse enumerates them with the native `PerformanceMode_GetManualFanSpeedRange(device, modeType, ...)` once per mode, after saving the current `DeviceConfig_FanMode` / `ManualFanMode` and restoring it afterwards (`PerformanceModeFeature.cs:281-392`, `SFPerformanceFeature.cs:39-132`). That save/restore suggests the native query changes the active fan mode transiently. **[INF]**
- Synapse's UI default RPMs when the device cannot answer: Balanced 4300, Ultrabook 3100, Productivity 4300, Gaming 4700, Custom 4700 (`BalancedSetting.cs`, `UltrabookSetting.cs`, ... in `Contract.System.PerformanceMode`).
- Max Fan: Synapse has no UI path for it on 650.

### 3.3 Wattage / CPU and GPU boost

- `Wattage {CPUWattageMode, GPUWattageMode, OnBatteryCPUWattageMode, OnBatteryGPUWattageMode, CPUBoostOn, GPUBoostOn, IsMaxFanEnabled}`. `WattageMode` = Low 0, Med 1, High 2, Extreme 3, Overclock 4 (`Contract.System.Wattage/.../WattageMode.cs`). `ThermalID` CPU=1, GPU=2.
- Write path `WattageFeature.cs:108-150`: `SetParamValue("DeviceConfig_AdvFanModeWattage", mcAdvFanModeWattage{Id=1 CPU, mode})` then Id=2 GPU. Log shows `ID: 1, Advance Fan Mode Wattage : Extreme` and `ID: 2 ... High` (62 sets).
- On battery Synapse writes `OnBattery*` values; if either is `Invalid` it skips (`WattageFeature.cs:56-84`).
- Natively: set = `0x0d07` size 3 (`0x10003a2b`), get = `0x0d87` (`0x10003290`), both with args carrying `Id` and the level. The DLL's args header omits the librazer leading store byte; librazer's verified layout is `[1, cluster, level]` (`command.rs:49-67`).
- `CPUBoostOn` / `GPUBoostOn` / `ISFGPUBoostStateResolver.SetGPUBoostStateValue` exist in the managed contract, but `Charlotte8FeatureImpl` (`:39`) does not implement `ISFGPUBoostStateResolver`. No separate "boost on/off" command for 650. **[C#]**
- Whether GPU accepts levels 3 and 4: Synapse's enum is shared, so unknown. librazer limits GPU to 0-2 (`types.rs:56-61`).

### 3.4 Charger and battery

- `Charger {CurrentWattage 230, RecommendedWattage 230, isLowWattage}` is read-only (`ChargerFeature.cs:36-78`; `Set` throws). Value on this machine: `isLowPower 0, currentWattage 230, recommendedWattage 230` (514 log lines in `Razer Synapse 3.log`).
- Wattage code table Synapse uses (`RzCtl_028A.dll@0x1005ec14`, 19 x u16, code -> watts): 0:0, 1:40, 2:45, 3:60, 4:65, 5:80, 6:90, 7:100, 8:120, **9:135**, 10:150, 11:180, 12:200, 13:230, 14:250, 15:310, **16:1**, 17:280, 18:330. Codes >= 0x13 are rejected (`cmp al,0x13`). librazer's table (`types.rs:358-378`) has `0x09 => 130` and adds `0x13 => 400`; neither is in Synapse's 650 table.
- Callback `AdapterPowerChanged(isLowPower, current, recommended)` also arrives asynchronously (`eFTCbEvent 99`, `PerformanceModeResolver.cs`). Trigger source (poll or HID input) **[?]**.
- BHO: Synapse offers 50, 55, 60, 65, 70, 75, 80 (default 80) and no "full charge once" override on 650.

### 3.5 GPU switching (MUX) and refresh rate

- `VGA {Information}`: `VGAInformation` Hybrid 0, Discrete 1, DDSonly 2 (`Contract.System.VGA/.../VGAInformation.cs`). Support check `VGAFeature.cs:36-66`: `DeviceConfig_SupportedFlag` bit0 == 0 means supported, then read `DeviceConfig_VGAInformation`. Set writes `mcMode{mode=(byte)Information}` (`:69-93`). UI shows a restart pop-up (`MuxControlWithRefreshRateVM.IsRestartPopUpVisible`).
- NAT: `0x10023ca0` reads class 0x0d id 0x09 (wire `0x0d89`), response byte at `args[1]` becomes `mcMode.mode`; `0x10025210` writes class 0x0d id 0x09 (wire `0x0d09`), size 2, one value byte. The support-flag path `0x100032cf` first asks the display driver (struct size 0x224, code `0x30007`, compares an id against 0x44/0x64/0x4c/0x6c) and falls back to `0x0d8b` (`0x10023af0`). All **medium confidence** because of 1.3.
- Refresh rates (`Charlotte8GPURefreshRate.cs:19-66`): driven by the 12th character (index 11) of `SKU_ID`: `C` -> 60/360; `D`, `G`, `L` -> 60/240; `F` -> 60/144; else 60. Same list for "Hybrid" and "Discrete". Panel IDs supported in `DeviceInstance.json`: `LGD0625`, `BOE0747`, `SDCA029`. Applied through Windows display APIs (`ChangeDisplaySettingsW`), JSON `RefreshRate {rate}`.
- `Charlotte8FeatureImpl.GetIsDDSSku` (`:1429-1459`) asks `DeviceConfig_IsDDSSKu`; `mode == 1` means DDS SKU (dGPU-only panel path). Command **[?]**.

### 3.6 Fn lock, trackpad, game mode

- Fn lock / media-key mode (`FunctionSwitch`) is a software remap: `FunctionSwitchFeature.DeviceSet` -> `_mappingFunctionLockResolver.SetFunctionLock(device, FNKeyState)` (`:46-60`). Related raw state `mcFunctionKeyState { byte alternateState; byte mediaState }` exists in the wrapper (class/id **[?]**). Without Synapse's `RzDev_028a.sys` the replacement needs its own handling (the EC keeps native Fn media keys unless Driver mode is on; see librazer `types.rs:89-97`).
- Trackpad: `JsonFeature` command `settouchpadsettings {status}` / `gettouchpadsettings` -> generic param `TouchpadStatus {status}` (`Charlotte8FeatureImpl.cs:1617-1625,1663-1683`). Implemented in `RzCtl_028A.dll` through the device-control interface (not a Razer EC command; the DLL contains class `CCirqueTrackpad`). Wire details **[?]**.
- Game mode (Win key lock): `GamingMode.State` On/Off via the mapping driver. Not EC.

### 3.7 Lighting

- Brightness: `Lighting_Brightness {ledid, brightness}`. Log: `ledid:0 brightness:0/100` set (all), `ledid:5 brightness:100` get (keyboard backlight). 22 of 93 sets came back `NOTIMPL` (log; `ledid:0` set while the same call elsewhere is OK, so treat `ledid:0` as best-effort).
- Effects: `Lighting_Effect` with `LEDID_LOGO` + `LEDEFFECT_STATICEFFECT`, `LEDID_NONE` + `LEDEFFECT_CUSTOMEFFECT`, `LEDEFFECT_SPECTRUMCYCLING` (48 sets). Format: `led id, led class, effect, ledeffectmode, ledeffectmode2, ledeffectspeed, matrixsize, RGB, RGB2`. `SystemLighting.LogoEffect` default `"static"`.
- Supported basic effects (from `DeviceInstance.json` and `Charlotte8DeviceInstance.cs`): static, breathing, spectrum, reactive, wave, ripple, fire, starlight, audiometer, ambient, colorwheel. `LightingEffectEnum`: SpectrumCycling, Fire, Wave, Ripple, Reactive, Static, Starlight, Breathing.
- Region info [LOG]: `region id 0, connected TRUE, numIndex 80` (per-key matrix, 80 indices); `Lighting_CustomFrameInfo` empty.
- `DeviceConfig_KbDeltaBrightness` ("brightness delta 0, Up") backs the Fn brightness keys (`Charlotte8FeatureImpl._brightnessCallback_BrightnessChangeEvent`, `:1009`).
- Per-power-state policy (software): `SystemLighting` has `PluggedInBrightness`, `OnBatteryBrightness` (IsOn, Brightness 0-100, LogoEffect) and `TurnOffOnBatteryLevel {State, Percentage default 50}`; `SystemLedPowerSettings` repeats that for PluggedIn / OnBattery / LinkState (`SystemLightingFeature.cs:201-268`, `Contract.System.Lighting/*`). The engine just calls the brightness setter.
- DLL has wrappers for lighting classes `0x03` (`0300 0301 0302 0303 030a 030b 030c 030d 0312 0313 0320`) and `0x0f` (`0f00 0f02 0f03 0f04 0f08 0f10`). librazer covers `0300/0302/0303/030a/030b/0f02/0f82`. Unused-by-librazer: `0301`, `030c`, `030d`, `0312`, `0313`, `0320`, `0f00`, `0f03`, `0f04`, `0f08`. Their use for 028A is **[?]**.

### 3.8 Command inventory of `RzCtl_028A.dll` (appendix-style, [NAT])

Only seven functions use the dword-header form (id, class, size): `0x10002ce0` (GetParam dispatcher: `0d02/4, 0d03/12, 0d07/3, 0d08/3`), `0x10003600` (`0d02`), `0x10003680` (`0d02`, `0d07`), `0x10003780` (`0d02`, `0d01/3`), `0x10003820` (SetParam dispatcher: `0d07/3`), `0x10025210` (`0d09/2`), `0x10035940` (`0708/2`). Laptop-specific commands by class:

| Wire cmd (set / get) | Where | Notes |
|---|---|---|
| `0d02` / `0d82` | perf mode + fan mode | in librazer |
| `0d01` / `0d81` | manual fan RPM / setpoint | in librazer |
| `0d07` / `0d87` | CPU/GPU boost | in librazer |
| `0d88` | fan actual RPM | in librazer |
| `0d03` / `0d83` (size 12) | **read in the manual-fan path, `0x10002e39`; response parse not decoded** | **not in librazer** |
| `0d06` / `0d86` | wrapper `0x10034fb0` | **not in librazer; use [?]** |
| `0d09` / `0d89` | VGA mode (see 3.5) | **not in librazer** |
| `0d8b`, `0d8c` | support flag, supported-mode bitmask | **not in librazer** |
| `0708` write | `0x10035940`, size 1 | **not in librazer; use [?]** |
| `070c` get (`078c`) | adapter level | in librazer |
| `070f` / `078f` | power-mode control byte (JSON `CPUBoostControl`) | in librazer (max-fan bit only) |
| `0712` / `0792` | battery charge limit | in librazer |
| `0713`, `070a`, `070b`, `070e`, `0702`, `0709`, `0703`, `0700`, `0701`, `0704` | class 0x07 wrappers (R/W) | **not in librazer; use [?]**; class 0x07 is power/battery |
| `0f10` / `0f90` | hardware info (DeviceHwInfoType3, DeviceName set at `0x10024150`) | librazer uses `0f90`/`0f10` as init for other PIDs (`descriptor.rs:130`) |
| classes `02`, `04`, `05`, `06`, `08`, `0b`, `10`, `15` | generic wrappers (roughly 120 of the 189 functions; count not audited) | present in the shared Razer library inside this DLL; no Synapse path found that uses them on 028A. **Do not probe.** |

Complete function list is reproducible with the capstone script that scans for `call [reg+0x514/0x518]` plus a class/id immediate; 189 functions in total.

## 4. Model-specific logic: `Configurator.650_0` vs `Configurator.650_130`

Both configurators drive the same implementation; only identity differs.

| Item | 650_0 | 650_130 | Evidence |
|---|---|---|---|
| Class | `Charlotte8` | `Charlotte8_82` | `Configurator.650_130/Configurator.Charlotte8_82/Charlotte8_82.cs` |
| Name | "Razer Blade" | "Razer Lambda X TensorBook" | `Charlotte8DeviceInstance.cs`, `Charlotte8_82DeviceInstance.cs` |
| Edition_ID | 0 | 130 | same |
| Product_ID | 650 | 650 | same |
| Feature list / impl | `Charlotte8FeatureList`, `Charlotte8FeatureImpl` | the same instances (injected) | `Charlotte8_82.cs` ctor |
| Layouts | English, UK, French, German, ... | same list | |
| Exit behaviour | `FeatureMode 4`: perf Balanced | `FeatureMode 4`: perf Custom, CPU Extreme, GPU High | `Charlotte8FeatureImpl.cs:471-497` |

Supported effects, UI and `DeviceInstance.json` are the same. Other Edition_ID-based branches: none found. SKU-dependent behaviour is by `SKU_ID` character 11 (refresh rate list, `Charlotte8GPURefreshRate.cs:28`).

## 5. Gaps to implement (prioritized)

Priority = value to bladectl times safety. R = read-only, W = write.

P0 (read-only, safe, high value):

1. **`0x0d8c` supported-mode bitmask** (R). Use it to build the perf-mode list per device instead of a hard-coded enum. Bits 0-4 -> modes 0-4. Evidence 2.1 row 4.
2. **Per-mode fan RPM ranges.** Replace the single `fan_rpm_range` (3500, 5000; `descriptor.rs:179`) with the table in 3.2 for this PID, or read them from the EC once the source command is found.
3. **Adapter level**: expose `current` and `recommended` watts and `isLowPower = current < recommended` (types.rs:342-401 already parses the second byte); fix `0x09 -> 135`; drop code `0x13` for 028A; treat code `0x10` as unknown.
4. **Weak-charger rule**: Synapse also forces Balanced when `isLowPower`, not only for USB-C. Compare `guard.rs:19-37`. On battery restrict to Balanced / Ultrabook-equivalent / Balanced_DC (Synapse list).

P1 (writes already in librazer, behaviour to copy):

5. After switching to Custom, wait 200 ms, read boost for CPU and GPU, write it back (`SetPerf` behaviour, `0x10003680`). Prevents boost resetting.
6. Map Synapse modes gaming (1) and ultrabook (3) once verified on hardware; today librazer's `PerfMode` (`types.rs:19-26`) lacks 1 and 3 and has Performance=2.
7. Battery limit UI: steps 50..80 by 5 and default 80 to match Synapse; librazer accepts 50..100.
8. Hotkey cycle order and power-source profiles (software only): Balanced -> Silent -> Custom (plugged in).

P2 (new reads/writes, need experiments):

9. **GPU mode (MUX)**: `0x0d89` read, `0x0d09` write (medium confidence), `0x0d8b` support flag. High risk (changes boot graphics mode, needs reboot). Read first.
10. **`0x070f`/`0x078f` full byte** (Synapse `CPUBoostControl`): read-only exposure of all bits before any write. librazer touches only bit 0x02.
11. `0x0d83` (size 12) read: likely fan table or limits; read-only probe is safe only after confirming it is a get (high bit set).

P3 (not EC, OS-level):

12. Refresh rate via Win32 `ChangeDisplaySettingsEx`, list by SKU letter (3.5). Panel-agnostic: enumerate modes instead of using the SKU letter.
13. Touchpad enable (Cirque): needs the Razer driver interface or Windows touchpad settings; skip initially.
14. Fn lock and key remap: out of reach without a driver; the UI can show state only.
15. Lighting: effect list is larger than librazer's four (static, reactive, ripple, fire, starlight, audiometer, ambient, colorwheel are software Chroma effects in Synapse, only breathing/spectrum/wave/static are firmware); implement firmware ones first.

## 6. Unknowns (not found, do not guess)

1. Wire encoding below the 4-byte request header (packet size, transaction id, CRC): librazer's `Packet` (`packet.rs:7-18`) is the verified one.
2. How a Synapse `PerformanceModeType` maps to the `0x0d02` mode byte (native in `RSy3_PerformanceMode.dll`). Names 0-5 in 2.2 are an index inference.
3. Source of `ManualFanSpdRange` min/max/default (EC read vs table). Candidate `0x0d03`/`0x0d83` size 12.
4. Fan control type (auto / forced auto / manual) read command and the forced-auto event source.
5. Whether Synapse's `DeviceMode 1` equals wire Driver mode `0x03`.
6. VGA set value semantics beyond Hybrid 0 / Discrete 1 / DDS 2, and which of `0d89` / `0d8b` is read for support.
7. `0x0d09` write size 2: which byte is the value (only one value byte is set in `0x10025210`; the second is unset).
8. Class/id of `FunctionKeyState`, `DeviceStatus`, `HIDControl`, `ExtGPUModule`, `ErrorCode`, `TimeStamp`.
9. Touchpad and BHO "full charge" override wire formats.
10. Command behind `IsDDSSKu` and `RequiresFirmwareVersion`.
11. Where `GetManualFanSpeedRange` (per-mode) ends up on the wire. Synapse saves and restores the fan setting around it, so the query may have a transient side effect on the running mode.
12. Which of lighting `030c/030d/0312/0313/0320` Synapse uses on this model.
13. Whether GPU accepts boost levels 3 and 4 in Custom mode.
14. `Razer Synapse 3.log`/Mw log contain no raw HID bytes. No packet capture was taken.

## 7. Risky commands and areas

| Risk | Where | Why |
|---|---|---|
| EC misconfiguration | `0x0d02` with unlisted mode byte (6, 7, anything not in the `0x0d8c` mask) | librazer's 6 and 7 are not in Synapse's name table for 0x028A. Read the mask first. |
| Fan below EC limit or above | `0x0d01` | Synapse's per-mode min/max (3.2) differ from librazer; the EC silently clamps (PLAN: set 3500 reads 3800). Always read back. Never hold manual RPM when hot; keep the fan guard. |
| Boost level out of range | `0x0d07` | Overclock/Extreme for GPU unverified; apply only in Custom. |
| GPU mode | `0x0d09` | Changes MUX/DDS boot mode, restart needed. A wrong value can leave the system on the wrong graphics path. Not for the first release. |
| Power-control byte | `0x070f` | Same byte holds max-fan and (per Synapse naming) CPU-boost bits. Read-modify-write only; librazer already does `others | mode`. |
| Unknown class 0x07 / 0x0d writes | `0708`, `0713`, `070a` ... `0d06`, `0d09` | Purpose unknown; do not probe on hardware. |
| Firmware / flash paths | none found in this DLL's laptop commands; updates are delivered by Razer Central (`Hub.RazerCentral.Updates`, `Common.Central.Updates`) with `BIOSMinVersion 2.2.0.0` / `ECMinVersion 1.3.0.0` gates | The class `0x00` (`0x0004`, `0x0084`) pair is only device mode. Do not implement update or bootloader commands. The `0x02`, `0x04`, `0x05`, `0x06`, `0x08`, `0x0b`, `0x10`, `0x15` wrappers in the DLL are unexplained; keep them out of any generic "raw command" UI. |
| Driver mode | `0x0004` `0x03` | Disables native Fn media keys (librazer `types.rs:89-97`); keep tied to the tray lifecycle. |
| Synapse running | | Synapse holds the device and rewrites modes (and sleeps 2 s before reading the charger). Keep librazer's Synapse-conflict detection. |

## 8. Reproduction notes

- Managed evidence: `rg` over `E:\code\sandbox\synapse-re\src`. Extra decompilation done for this report: `Contract.Common`, `Razer.Synapse3.ViewModels`, `Razer.Synapse3.Charlotte8Model`, `Razer.Synapse3.Charlotte8ViewModel`, `RzCtl_ManagedWrapper` (C++/CLI, types only, no packet code).
- Native: `C:\ProgramData\Razer\Synapse3\Service\Bin\Devices\Mw\RzCtl_028A.dll`, 32-bit, image base `0x10000000`. Helper scripts (`rz.py`, `u.py`, `w.py`) were run from `C:\Users\kapsikkum\AppData\Local\Temp\opencode` and are not part of the repo.
- Jump tables: GetParam dispatcher `0x10002ce0` (index table `0x100034a0`, targets `0x10003468`), SetParam dispatcher `0x10003820` (index table `0x10003ab4`, targets `0x10003a98`).
- JSON generic params registered at `0x10006b40`-`0x10007000`: `CPUBoostControl` (get `0x10005890`, set `0x10006370`), `TouchpadStatus` (`0x10005cb0` / `0x100067c0`), `RefreshRate` (`0x10005b10` / `0x100064b0`), `BatteryChargeLimiter` (`0x10005740` / `0x10006050`).