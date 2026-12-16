#!/usr/bin/env python3
"""A headless OpenXR probe (spec 14 Phase 11, the WiVRn row): loads the
system's OpenXR loader, creates an instance against the runtime the loader
picks (set XR_RUNTIME_JSON to choose one), prints the runtime's name and
version and asks for a head-mounted display.

No GPU, no window and no headset needed; nothing is rendered. Exit codes:
  0  the runtime answered and a headset is there
  2  the runtime answered, no headset (XR_ERROR_FORM_FACTOR_UNAVAILABLE)
  3  no OpenXR loader
  4  the loader found no runtime or the instance failed
Output lines (for scripts): `runtime: NAME VERSION`, `system: ...`.

Usage: XR_RUNTIME_JSON=/path/openxr_x.json scripts/openxr-probe.py
"""

import ctypes
import ctypes.util
import sys

XR_TYPE_INSTANCE_CREATE_INFO = 3
XR_TYPE_SYSTEM_GET_INFO = 4
XR_TYPE_SYSTEM_PROPERTIES = 5
XR_TYPE_INSTANCE_PROPERTIES = 32
XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY = 1
XR_ERROR_FORM_FACTOR_UNAVAILABLE = -35
XR_API_VERSION_1_0 = (1 << 48) | (0 << 32) | 0


class ApplicationInfo(ctypes.Structure):
    _fields_ = [
        ("applicationName", ctypes.c_char * 128),
        ("applicationVersion", ctypes.c_uint32),
        ("engineName", ctypes.c_char * 128),
        ("engineVersion", ctypes.c_uint32),
        ("apiVersion", ctypes.c_uint64),
    ]


class InstanceCreateInfo(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int32),
        ("next", ctypes.c_void_p),
        ("createFlags", ctypes.c_uint64),
        ("applicationInfo", ApplicationInfo),
        ("enabledApiLayerCount", ctypes.c_uint32),
        ("enabledApiLayerNames", ctypes.c_void_p),
        ("enabledExtensionCount", ctypes.c_uint32),
        ("enabledExtensionNames", ctypes.c_void_p),
    ]


class InstanceProperties(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int32),
        ("next", ctypes.c_void_p),
        ("runtimeVersion", ctypes.c_uint64),
        ("runtimeName", ctypes.c_char * 128),
    ]


class SystemGetInfo(ctypes.Structure):
    _fields_ = [
        ("type", ctypes.c_int32),
        ("next", ctypes.c_void_p),
        ("formFactor", ctypes.c_int32),
    ]


class SystemProperties(ctypes.Structure):
    # Only the head of XrSystemProperties; the rest is padding big enough
    # for the graphics and tracking properties the runtime fills in.
    _fields_ = [
        ("type", ctypes.c_int32),
        ("next", ctypes.c_void_p),
        ("systemId", ctypes.c_uint64),
        ("vendorId", ctypes.c_uint32),
        ("systemName", ctypes.c_char * 256),
        ("rest", ctypes.c_uint8 * 64),
    ]


def version(v):
    return f"{v >> 48}.{(v >> 32) & 0xFFFF}.{v & 0xFFFFFFFF}"


def main():
    lib = None
    for name in ("libopenxr_loader.so.1", ctypes.util.find_library("openxr_loader")):
        if not name:
            continue
        try:
            lib = ctypes.CDLL(name)
            break
        except OSError:
            pass
    if lib is None:
        print("no OpenXR loader (libopenxr_loader.so.1)")
        return 3

    info = InstanceCreateInfo()
    info.type = XR_TYPE_INSTANCE_CREATE_INFO
    info.applicationInfo.applicationName = b"ocw-openxr-probe"
    info.applicationInfo.engineName = b"ocw"
    info.applicationInfo.apiVersion = XR_API_VERSION_1_0
    instance = ctypes.c_uint64(0)
    r = lib.xrCreateInstance(ctypes.byref(info), ctypes.byref(instance))
    if r != 0:
        print(f"xrCreateInstance failed: {r}")
        return 4
    props = InstanceProperties()
    props.type = XR_TYPE_INSTANCE_PROPERTIES
    lib.xrGetInstanceProperties(instance, ctypes.byref(props))
    print(f"runtime: {props.runtimeName.decode(errors='replace')} {version(props.runtimeVersion)}")

    get = SystemGetInfo()
    get.type = XR_TYPE_SYSTEM_GET_INFO
    get.formFactor = XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY
    system = ctypes.c_uint64(0)
    r = lib.xrGetSystem(instance, ctypes.byref(get), ctypes.byref(system))
    code = 0
    if r == XR_ERROR_FORM_FACTOR_UNAVAILABLE:
        print("system: no headset connected (XR_ERROR_FORM_FACTOR_UNAVAILABLE)")
        code = 2
    elif r != 0:
        print(f"system: xrGetSystem failed: {r}")
        code = 4
    else:
        sp = SystemProperties()
        sp.type = XR_TYPE_SYSTEM_PROPERTIES
        lib.xrGetSystemProperties(instance, system, ctypes.byref(sp))
        print(f"system: {sp.systemName.decode(errors='replace')}")
    lib.xrDestroyInstance(instance)
    return code


if __name__ == "__main__":
    sys.exit(main())
