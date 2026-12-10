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


DEVICES = {"keyboard": keyboard(), "mouse": mouse()}
PENDING_EVENTS = {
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
        return copy.deepcopy(value)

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
