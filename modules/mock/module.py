#!/usr/bin/env python3
"""Charlotte mock module.

Implements module protocol v1 over stdin/stdout using only the standard
library. State is in memory. Nothing except protocol lines is written to
stdout; diagnostics, if any, belong on stderr.
"""

import copy
import json
import os
import sys
import time

PROTOCOL_VERSION = 1
MODULE_ABI = 1
CORE_TARGET = "0.1.0"


class Reject(Exception):
    def __init__(self, code, message):
        super().__init__(message)
        self.code = code
        self.message = message


def fail(code, message):
    return {"error": {"code": code, "message": message}}


def is_color(value):
    if not isinstance(value, str) or len(value) != 7 or value[0] != "#":
        return False
    return all(char in "0123456789abcdefABCDEF" for char in value[1:])


def number(value):
    if isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        return value
    return None


KEY_ROWS = 3
KEY_COLS = 3
KEY_IDS = [f"k{row}{col}" for row in range(KEY_ROWS) for col in range(KEY_COLS)]

BUTTON_IDS = ["left", "right", "middle", "back", "forward"]
ZONE_IDS = ["logo", "wheel"]
REPORT_RATES = [125, 250, 500, 1000]


def matrix_layout():
    return {
        "rows": KEY_ROWS,
        "cols": KEY_COLS,
        "keys": [
            {"row": row, "col": col, "id": f"k{row}{col}"}
            for row in range(KEY_ROWS)
            for col in range(KEY_COLS)
        ],
    }


def report_rate_caps():
    return {
        "kind": "enum",
        "label": "Report rate",
        "options": [
            {"value": rate, "label": f"{rate} Hz"} for rate in REPORT_RATES
        ],
        "default": 1000,
    }


def keyboard():
    state = {
        "light.brightness": 70,
        "light.matrix": {key: "#ff8800" for key in KEY_IDS},
        "report.rate": 1000,
        "firmware": "1.0.0-mock",
    }
    device = {
        "id": "keyboard",
        "vendor": "Charlotte",
        "model": "Mock Keyboard",
        "pid": 0x1001,
        "unit_id": "MOCK-KB-0001",
        "transport": "usb",
        "panels": [
            {
                "id": "lighting",
                "label": "Lighting",
                "order": 0,
                "settings": ["light.brightness", "light.matrix"],
            },
            {
                "id": "performance",
                "label": "Performance",
                "order": 1,
                "settings": ["report.rate", "firmware"],
            },
        ],
        "settings": {
            "light.brightness": {
                "kind": "slider",
                "label": "Brightness",
                "min": 0,
                "max": 100,
                "step": 5,
                "unit": "%",
                "default": 70,
            },
            "light.matrix": {
                "kind": "matrix",
                "label": "Per-key lighting",
                "layout": matrix_layout(),
            },
            "report.rate": report_rate_caps(),
            "firmware": {"kind": "readout", "label": "Firmware"},
        },
        "state": state,
        "sensors": [
            {"id": "battery", "label": "Battery", "unit": "%", "value": 87}
        ],
    }
    return device


DRIFT_STEP = {}


def drift(device):
    """Simulate the hardware changing on its own (a DPI button, a draining
    battery). Only used when CHARLOTTE_MOCK_DRIFT=1, to test live refresh."""
    step = DRIFT_STEP[device["id"]] = DRIFT_STEP.get(device["id"], 0) + 1
    if "dpi" in device["state"]:
        device["state"]["dpi"] = (800, 1600, 3200)[step % 3]
    for sensor in device["sensors"]:
        sensor["value"] = max(0, 87 - step)


def mouse():
    state = {
        "light.zones": {"logo": "#00ff00", "wheel": "#ff0000"},
        "light.brightness": 60,
        "dpi": 1600,
        "report.rate": 1000,
        "buttons.map": {
            "left": "left-click",
            "right": "right-click",
            "middle": "middle-click",
            "back": "back",
            "forward": "forward",
        },
    }
    device = {
        "id": "mouse",
        "vendor": "Charlotte",
        "model": "Mock Mouse",
        "pid": 0x1002,
        "unit_id": "MOCK-MS-0002",
        "transport": {"receiver": {"slot": 2}},
        "panels": [
            {
                "id": "lighting",
                "label": "Lighting",
                "order": 0,
                "settings": ["light.zones", "light.brightness"],
            },
            {
                "id": "performance",
                "label": "Performance",
                "order": 1,
                "settings": ["dpi", "report.rate"],
            },
            {"id": "buttons", "label": "Buttons", "order": 2, "settings": ["buttons.map"]},
        ],
        "settings": {
            "light.zones": {
                "kind": "zones",
                "label": "Lighting zones",
                "zones": [
                    {"id": "logo", "label": "Logo"},
                    {"id": "wheel", "label": "Wheel"},
                ],
            },
            "light.brightness": {
                "kind": "slider",
                "label": "Brightness",
                "min": 0,
                "max": 100,
                "step": 5,
                "unit": "%",
                "default": 60,
            },
            "dpi": {
                "kind": "slider",
                "label": "DPI",
                "min": 100,
                "max": 25600,
                "step": 50,
                "unit": "dpi",
                "default": 1600,
            },
            "report.rate": report_rate_caps(),
            "buttons.map": {
                "kind": "buttons",
                "label": "Button actions",
                "buttons": [
                    {"id": "left", "label": "Left click"},
                    {"id": "right", "label": "Right click"},
                    {"id": "middle", "label": "Middle click"},
                    {"id": "back", "label": "Back"},
                    {"id": "forward", "label": "Forward"},
                ],
            },
        },
        "state": state,
        "sensors": [],
    }
    return device



# ---------------------------------------------------------------------------
# Macro-capable fake mouse, only present when CHARLOTTE_MOCK_MACROS=1. It lets
# the button picker and the macro editor be developed and shown without a real
# device: values are validated like a module would, kept in memory and read
# back with a rendered "script".
# ---------------------------------------------------------------------------

MACRO_SLOTS = ["1", "2", "3", "4"]
MACRO_MODES = [
    {"value": "once", "label": "Run once", "fields": ["hold_ms"]},
    {"value": "repeat", "label": "Repeat N times", "fields": ["count", "interval_ms", "hold_ms"]},
    {"value": "while_pressed", "label": "Repeat while held", "fields": ["interval_ms", "hold_ms"]},
    {"value": "toggle", "label": "Toggle on / off", "fields": ["interval_ms", "hold_ms"]},
    {"value": "hold_release", "label": "Hold until released", "fields": []},
]
MACRO_STEP_KINDS = [
    {"value": "tap", "label": "Tap keys", "fields": ["keys", "hold_ms"]},
    {"value": "down", "label": "Press key", "fields": ["keys"]},
    {"value": "up", "label": "Release key", "fields": ["keys"]},
    {"value": "click", "label": "Click mouse button", "fields": ["button"]},
    {"value": "mouse_down", "label": "Press mouse button", "fields": ["button"]},
    {"value": "mouse_up", "label": "Release mouse button", "fields": ["button"]},
    {"value": "delay", "label": "Wait", "fields": ["ms"]},
]
MACRO_KEYS = (
    [chr(c) for c in range(ord("a"), ord("z") + 1)]
    + [str(n) for n in range(10)]
    + [f"f{n}" for n in range(1, 25)]
    + ["enter", "esc", "backspace", "tab", "space", "left", "right", "up", "down",
       "home", "end", "pageup", "pagedown", "insert", "delete", "comma", "period",
       "slash", "semicolon", "quote", "grave", "lbracket", "rbracket", "minus", "equals",
       "ctrl", "shift", "alt", "super", "rctrl", "rshift", "ralt", "rsuper"]
)
MACRO_ACTIONS = [
    ("mouse:left", "Left click"), ("mouse:right", "Right click"),
    ("mouse:middle", "Middle click"), ("mouse:back", "Back"), ("mouse:forward", "Forward"),
    ("special:next_dpi", "DPI up"), ("special:prev_dpi", "DPI down"),
    ("special:cycle_profile", "Profile cycle"), ("special:tilt_left", "Wheel tilt left"),
    ("special:tilt_right", "Wheel tilt right"), ("disabled", "Disabled"),
    ("key:ctrl+c", "Key: Copy (Ctrl+C)"), ("key:ctrl+v", "Key: Paste (Ctrl+V)"),
]
MACRO_BUTTONS = [
    ("b1", "Left click", "mouse:left"), ("b2", "Right click", "mouse:right"),
    ("b3", "Middle click (wheel press)", "mouse:middle"), ("b4", "Back (thumb)", "mouse:back"),
    ("b5", "Forward (thumb)", "mouse:forward"), ("b6", "DPI shift", "special:next_dpi"),
    ("b7", "Wheel tilt right", "special:tilt_right"), ("b8", "Wheel tilt left", "special:tilt_left"),
]


def macro_ms(value, what, low=1):
    if isinstance(value, bool) or not isinstance(value, int) or not low <= value <= 65535:
        raise Reject("rejected", f"{what} must be a whole number from {low} to 65535")
    return value


def macro_keys(raw, single, where):
    if not isinstance(raw, str) or not raw.strip():
        raise Reject("rejected", f"{where}: needs keys")
    names = [part.strip().lower() for part in raw.split("+")]
    for name in names:
        if name not in MACRO_KEYS:
            raise Reject("rejected", f"{where}: unknown key {name!r}")
    if single and len(names) != 1:
        raise Reject("rejected", f"{where}: this step takes exactly one key")
    return "+".join(names)


def macro_script(value, slot):
    """Validate a structured macro and render it as text, like a real module."""
    if isinstance(value, str):
        return {"mode": "once", "steps": [{"type": "tap", "keys": part.strip()}
                                          for part in value.split(";") if part.strip()],
                "script": value}
    if not isinstance(value, dict):
        raise Reject("rejected", f"macro {slot}: must be script text or an object")
    mode = value.get("mode", "once")
    fields = {m["value"]: m["fields"] for m in MACRO_MODES}
    if mode not in fields:
        raise Reject("rejected", f"macro {slot}: unknown mode {mode!r}")
    name = value.get("name", "")
    if not isinstance(name, str) or len(name) > 32:
        raise Reject("rejected", f"macro {slot}: name must be text up to 32 characters")
    steps = value.get("steps")
    if not isinstance(steps, list) or not steps:
        raise Reject("rejected", f"macro {slot}: add at least one step")
    out_steps, parts = [], []
    for index, step in enumerate(steps, 1):
        where = f"macro {slot} step {index}"
        kind = step.get("type") if isinstance(step, dict) else None
        if kind == "delay":
            ms = macro_ms(step.get("ms"), f"{where}: wait")
            out_steps.append({"type": "delay", "ms": ms})
            parts.append(f"delay {ms}")
        elif kind in ("click", "mouse_down", "mouse_up"):
            button = step.get("button")
            if button not in ("left", "right", "middle", "back", "forward"):
                raise Reject("rejected", f"{where}: unknown mouse button {button!r}")
            out_steps.append({"type": kind, "button": button})
            parts.append(f"{kind}:{button}")
        elif kind in ("tap", "down", "up"):
            keys = macro_keys(step.get("keys"), kind != "tap", where)
            clean = {"type": kind, "keys": keys}
            if kind == "tap" and step.get("hold_ms"):
                clean["hold_ms"] = macro_ms(step["hold_ms"], f"{where}: hold")
            out_steps.append(clean)
            parts.append(keys if kind == "tap" else f"{kind}:{keys}")
        else:
            raise Reject("rejected", f"{where}: unknown step type {kind!r}")
    clean = {"mode": mode, "steps": out_steps}
    if name:
        clean["name"] = name
    head = ""
    if "count" in fields[mode]:
        count = value.get("count")
        if isinstance(count, bool) or not isinstance(count, int) or not 1 <= count <= 1000:
            raise Reject("rejected", f"macro {slot}: count must be a whole number from 1 to 1000")
        clean["count"] = count
        head += f"repeat {count}"
    for field, word in (("interval_ms", "interval"), ("hold_ms", "hold")):
        if field in fields[mode] and value.get(field):
            clean[field] = macro_ms(value[field], f"macro {slot}: {word}")
            head += f" {word} {clean[field]}ms"
    body = "; ".join(parts)
    if mode == "once":
        script = body
    elif mode == "repeat":
        script = f"{head} {{ {body} }}"
    elif mode == "hold_release":
        script = f"hold {out_steps[0]['keys']} until release"
    else:
        script = f"{'while pressed' if mode == 'while_pressed' else 'toggle'}{head} {{ {body} }}"
    clean["script"] = script
    return clean


def macro_mouse():
    state = {
        "dpi": 1600,
        "buttons.actions": {bid: default for bid, _, default in MACRO_BUTTONS},
        "macros": {slot: {"mode": "once", "steps": [], "script": ""} for slot in MACRO_SLOTS},
    }
    actions = [{"value": v, "label": l} for v, l in MACRO_ACTIONS]
    for slot in MACRO_SLOTS:
        actions.append({"value": f"macro:{slot}", "label": f"Macro {slot}",
                        "label_from": {"setting": "macros", "id": slot, "field": "name"}})
    return {
        "id": "macro-mouse",
        "vendor": "Charlotte",
        "model": "Mock Macro Mouse",
        "pid": 0x1003,
        "unit_id": "MOCK-MM-0003",
        "transport": "usb",
        "class": "mouse",
        "panels": [
            {"id": "performance", "label": "Performance", "order": 0, "settings": ["dpi"]},
            {"id": "buttons", "label": "Buttons", "order": 1,
             "settings": ["buttons.actions", "macros"]},
        ],
        "settings": {
            "dpi": {"kind": "slider", "label": "DPI", "min": 100, "max": 25600,
                    "step": 50, "unit": "dpi", "default": 1600},
            "buttons.actions": {
                "kind": "buttons",
                "label": "Button assignments",
                "buttons": [{"id": bid, "label": label} for bid, label, _ in MACRO_BUTTONS],
                "options": actions,
                "keys": MACRO_KEYS,
                "custom_hint": "key:ctrl+shift+a, mouse:left, macro:1, disabled",
            },
            "macros": {
                "kind": "macro_editor",
                "label": "Macros",
                "buttons": [{"id": slot, "label": f"Macro {slot}"} for slot in MACRO_SLOTS],
                "modes": MACRO_MODES,
                "step_kinds": MACRO_STEP_KINDS,
                "keys": MACRO_KEYS,
                "mouse_buttons": ["left", "right", "middle", "back", "forward"],
                "limits": {"min_ms": 1, "max_ms": 65535, "max_count": 1000, "max_name": 32,
                           "default_hold_ms": 20, "device_overhead_ms": 3},
            },
        },
        "state": state,
        "sensors": [],
    }


def validate_macro_mouse(device, key, value):
    if key == "dpi":
        number_value = number(value)
        if number_value is None:
            raise Reject("rejected", "dpi must be a number")
        return clamp(int(round(number_value / 50.0) * 50), 100, 25600)
    if key == "buttons.actions":
        if not isinstance(value, dict) or not value:
            raise Reject("rejected", "buttons value must be a non-empty object")
        allowed = {v for v, _ in MACRO_ACTIONS} | {f"macro:{s}" for s in MACRO_SLOTS}
        merged = dict(device["state"]["buttons.actions"])
        for button_id, action in value.items():
            if button_id not in merged:
                raise Reject("rejected", f"unknown button {button_id!r}")
            if not isinstance(action, str) or not (action in allowed or action.startswith("key:")):
                raise Reject("rejected", f"unknown action {action!r} for {button_id}")
            merged[button_id] = action
        if "mouse:left" not in merged.values():
            raise Reject("rejected", "refusing to leave the mouse without a left-click button")
        return merged
    if key == "macros":
        if not isinstance(value, dict) or not value:
            raise Reject("rejected", "macros value must be a non-empty object")
        merged = copy.deepcopy(device["state"]["macros"])
        for slot, entry in value.items():
            if slot not in merged:
                raise Reject("rejected", f"unknown macro slot {slot!r}")
            merged[slot] = macro_script(entry, slot)
        return merged
    raise Reject("unsupported", f"setting {key!r} is read-only")


DEVICES = {"keyboard": keyboard(), "mouse": mouse()}
if os.environ.get("CHARLOTTE_MOCK_MACROS") == "1":
    DEVICES["macro-mouse"] = macro_mouse()
PENDING_EVENTS = {
    "macro-mouse": [],
    "keyboard": [
        {
            "device": "keyboard",
            "kind": "battery",
            "data": {"percent": 87, "charging": False},
        }
    ],
    "mouse": [],
}


def clamp(value, low, high):
    return max(low, min(high, value))


def nearest(options, value):
    return min(options, key=lambda option: abs(option - value))


def validate(device_id, key, value):
    device = DEVICES[device_id]
    if key not in device["settings"]:
        raise Reject("unsupported", f"unknown setting {key!r} on {device_id}")
    if device_id == "macro-mouse":
        return validate_macro_mouse(device, key, value)

    if key == "light.brightness":
        number_value = number(value)
        if number_value is None:
            raise Reject("rejected", "brightness must be a number")
        rounded = int(round(clamp(number_value, 0, 100) / 5.0) * 5)
        return clamp(rounded, 0, 100)

    if key == "light.matrix":
        if not isinstance(value, dict):
            raise Reject("rejected", "matrix value must be an object of key id -> colour")
        for key_id, colour in value.items():
            if key_id not in KEY_IDS:
                raise Reject("rejected", f"unknown key {key_id!r}")
            if not is_color(colour):
                raise Reject("rejected", f"bad colour for {key_id!r}: {colour!r}")
        return copy.deepcopy(value)

    if key == "light.zones":
        if not isinstance(value, dict):
            raise Reject("rejected", "zones value must be an object of zone id -> colour")
        for zone_id, zone_value in value.items():
            if zone_id not in ZONE_IDS:
                raise Reject("rejected", f"unknown zone {zone_id!r}")
            if is_color(zone_value):
                continue
            if isinstance(zone_value, dict):
                effect = zone_value.get("effect")
                if effect not in ("off", "fixed", "breathing", "cycle"):
                    raise Reject("rejected", f"bad effect for {zone_id!r}: {effect!r}")
                if effect in ("fixed", "breathing") and not is_color(zone_value.get("color")):
                    raise Reject("rejected", f"bad colour for {zone_id!r}: {zone_value.get('color')!r}")
                continue
            raise Reject("rejected", f"bad colour for {zone_id!r}: {zone_value!r}")
        return copy.deepcopy(value)

    if key == "dpi":
        number_value = number(value)
        if number_value is None:
            raise Reject("rejected", "dpi must be a number")
        stepped = int(round(clamp(number_value, 100, 25600) / 50.0) * 50)
        return clamp(stepped, 100, 25600)

    if key == "report.rate":
        number_value = number(value)
        if number_value is None:
            raise Reject("rejected", "report rate must be a number")
        return nearest(REPORT_RATES, number_value)

    if key == "buttons.map":
        if not isinstance(value, dict) or not value:
            raise Reject("rejected", "buttons value must be a non-empty object")
        for button_id, action in value.items():
            if button_id not in BUTTON_IDS:
                raise Reject("rejected", f"unknown button {button_id!r}")
            if not isinstance(action, str) or not action:
                raise Reject("rejected", f"bad action for {button_id!r}")
        merged = copy.deepcopy(device["state"].get("buttons.map", {}))
        merged.update(value)
        return merged

    raise Reject("unsupported", f"setting {key!r} is read-only")


def find_device(device_id):
    device = DEVICES.get(device_id)
    if device is None:
        raise Reject("disconnected", f"unknown device {device_id!r}")
    return device


def handle(message):
    op = message.get("op")

    if op == "hello":
        if message.get("v") != PROTOCOL_VERSION:
            return fail("protocol", f"unsupported protocol version {message.get('v')!r}")
        if message.get("abi") != MODULE_ABI:
            return fail("unsupported", f"module requires abi {MODULE_ABI}")
        return {
            "ok": True,
            "name": "Charlotte Mock Module",
            "version": "0.1.0",
            "os": ["linux", "windows"],
            "arch": ["x86_64"],
            "requires": {"abi": MODULE_ABI},
        }

    if op == "enumerate":
        return {
            "devices": [
                {key: copy.deepcopy(value) for key, value in device.items() if key not in ("state", "sensors")}
                for device in DEVICES.values()
            ]
        }

    if op == "open":
        try:
            device = find_device(message.get("id"))
        except Reject as rejected:
            return fail(rejected.code, rejected.message)
        return {"ok": True, "id": device["id"]}

    if op == "read":
        try:
            device = find_device(message.get("id"))
        except Reject as rejected:
            return fail(rejected.code, rejected.message)
        if os.environ.get("CHARLOTTE_MOCK_DRIFT") == "1":
            drift(device)
        return {
            "state": copy.deepcopy(device["state"]),
            "sensors": copy.deepcopy(device["sensors"]),
        }

    if op == "apply":
        delay = os.environ.get("CHARLOTTE_MOCK_DELAY_MS")
        if delay:
            try:
                delay_ms = int(delay)
            except ValueError:
                delay_ms = 0
            time.sleep(delay_ms / 1000)
        try:
            device = find_device(message.get("id"))
            key = message.get("key")
            if not isinstance(key, str):
                raise Reject("rejected", "apply requires a string key")
            if "value" not in message:
                raise Reject("rejected", "apply requires a value")
            actual = validate(device["id"], key, message["value"])
        except Reject as rejected:
            return fail(rejected.code, rejected.message)
        device["state"][key] = actual
        return {"actual": copy.deepcopy(actual), "state": copy.deepcopy(device["state"])}

    if op == "events":
        device_id = message.get("id")
        if device_id not in DEVICES:
            return fail("disconnected", f"unknown device {device_id!r}")
        pending = PENDING_EVENTS[device_id]
        if pending:
            return {"events": [pending.pop(0)]}
        return {"timeout": True}

    if op == "shutdown":
        return {"ok": True}

    return fail("protocol", f"unknown op {op!r}")


def emit(value):
    sys.stdout.write(json.dumps(value, separators=(",", ":")) + "\n")
    sys.stdout.flush()


def main():
    for line in sys.stdin:
        line = line.strip()
        if not line:
            continue
        try:
            message = json.loads(line)
        except json.JSONDecodeError as error:
            emit(fail("protocol", f"malformed JSON: {error}"))
            continue
        if not isinstance(message, dict):
            emit(fail("protocol", "request must be a JSON object"))
            continue
        emit(handle(message))
        if message.get("op") == "shutdown":
            return 0
    return 0


if __name__ == "__main__":
    sys.exit(main())
